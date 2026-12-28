use sha2::{Digest, Sha256};

use crate::patch::{HEADER, Patched};

const PAGE: u64 = 0x4000;
const OS_VERSION: u32 = 26 << 16;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Ios,
    IosSimulator,
    MacOs,

    LinuxTest,
}

struct Segment<'a> {
    name: &'static str,
    address: u64,
    size: u64,
    offset: u64,
    file_size: u64,
    protection: u32,

    sections: &'a [(&'static str, u64, u64, u32)],
}

pub fn dylib(patched: &Patched, name: &str, platform: Platform) -> Vec<u8> {
    const EXECUTABLE: u32 = 0x8000_0400;
    const HAS_CODE: u32 = 0x400;

    let text_size = patched.data.next_multiple_of(PAGE);
    let data_end = patched.glue + PAGE;
    let image_end = patched.base + patched.image.len() as u64;

    let mut file = vec![0u8; data_end as usize];
    let at = HEADER as usize;
    file[at..at + patched.trampolines.len()].copy_from_slice(&patched.trampolines);
    let at = patched.base as usize;
    file[at..at + patched.image.len()].copy_from_slice(&patched.image);

    let linkedit = [0u8; 8];
    let linkedit_offset = file.len() as u64;
    file.extend_from_slice(&linkedit);

    let elf_data = (text_size, image_end.saturating_sub(text_size));
    let text_sections = [
        (
            "__tramp",
            HEADER,
            patched.trampolines.len() as u64,
            EXECUTABLE,
        ),
        (
            "__elf",
            patched.base,
            image_end.min(text_size) - patched.base,
            HAS_CODE,
        ),
    ];
    let data_sections = [
        ("__elfdata", elf_data.0, elf_data.1, 0),
        ("__glue", patched.glue, PAGE, 0),
    ];
    let data_sections = if elf_data.1 == 0 {
        &data_sections[1..]
    } else {
        &data_sections[..]
    };
    let segments = [
        Segment {
            name: "__TEXT",
            address: 0,
            size: text_size,
            offset: 0,
            file_size: text_size,
            protection: 5,
            sections: &text_sections,
        },
        Segment {
            name: "__DATA",
            address: text_size,
            size: data_end - text_size,
            offset: text_size,
            file_size: data_end - text_size,
            protection: 3,
            sections: data_sections,
        },
        Segment {
            name: "__LINKEDIT",
            address: data_end,
            size: PAGE,
            offset: linkedit_offset,
            file_size: linkedit.len() as u64,
            protection: 1,
            sections: &[],
        },
    ];

    let mut commands = Commands::default();
    for segment in &segments {
        commands.segment(segment);
    }
    let install = format!("@rpath/{name}.framework/{name}");
    commands.dylib(0xd, &install);
    commands.dylib(0xc, "/usr/lib/libSystem.B.dylib");
    let uuid = Sha256::digest(&file);
    commands.add(0x1b, &uuid[..16]);
    let platform = match platform {
        Platform::MacOs => 1,
        Platform::IosSimulator => 7,
        Platform::Ios | Platform::LinuxTest => 2,
    };
    commands.add(0x32, &words(&[platform, OS_VERSION, OS_VERSION, 0]));

    commands.add(0x8000_0022, &[0; 40]);
    commands.add(
        0x2,
        &words(&[
            linkedit_offset as u32,
            0,
            linkedit_offset as u32,
            linkedit.len() as u32,
        ]),
    );
    commands.add(0xb, &[0; 72]);

    let header = words(&[
        0xfeed_facf,
        0x0100_000c,
        0,
        6,
        commands.count,
        commands.bytes.len() as u32,
        0x85,
        0,
    ]);
    assert!((header.len() + commands.bytes.len()) as u64 <= HEADER / 2);
    file[..header.len()].copy_from_slice(&header);
    file[header.len()..header.len() + commands.bytes.len()].copy_from_slice(&commands.bytes);
    file
}

fn words(values: &[u32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

fn name16(name: &str) -> [u8; 16] {
    let mut out = [0u8; 16];
    out[..name.len()].copy_from_slice(name.as_bytes());
    out
}

#[derive(Default)]
struct Commands {
    bytes: Vec<u8>,
    count: u32,
}

impl Commands {
    fn add(&mut self, command: u32, body: &[u8]) {
        self.bytes.extend_from_slice(&command.to_le_bytes());
        self.bytes
            .extend_from_slice(&(body.len() as u32 + 8).to_le_bytes());
        self.bytes.extend_from_slice(body);
        self.count += 1;
    }

    fn segment(&mut self, segment: &Segment<'_>) {
        let mut body = name16(segment.name).to_vec();
        for value in [
            segment.address,
            segment.size,
            segment.offset,
            segment.file_size,
        ] {
            body.extend_from_slice(&value.to_le_bytes());
        }
        body.extend(words(&[
            segment.protection,
            segment.protection,
            segment.sections.len() as u32,
            0,
        ]));
        for &(name, address, size, flags) in segment.sections {
            body.extend_from_slice(&name16(name));
            body.extend_from_slice(&name16(segment.name));
            body.extend_from_slice(&address.to_le_bytes());
            body.extend_from_slice(&size.to_le_bytes());

            body.extend(words(&[address as u32, 2, 0, 0, flags, 0, 0, 0]));
        }
        self.add(0x19, &body);
    }

    fn dylib(&mut self, command: u32, path: &str) {
        let mut body = words(&[24, 1, 0x1_0000, 0x1_0000]);
        body.extend_from_slice(path.as_bytes());

        body.resize((body.len() + 1 + 8).next_multiple_of(8) - 8, 0);
        self.add(command, &body);
    }
}

pub fn info_plist(name: &str, platform: Platform) -> String {
    let identifier: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let supported = match platform {
        Platform::MacOs => "MacOSX",
        Platform::IosSimulator => "iPhoneSimulator",
        Platform::Ios | Platform::LinuxTest => "iPhoneOS",
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleExecutable</key><string>{name}</string>
    <key>CFBundleIdentifier</key><string>app.vleerapp.fairplay.{identifier}</string>
    <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
    <key>CFBundlePackageType</key><string>FMWK</string>
    <key>CFBundleShortVersionString</key><string>1.0</string>
    <key>CFBundleVersion</key><string>1</string>
    <key>CFBundleSupportedPlatforms</key><array><string>{supported}</string></array>
    <key>MinimumOSVersion</key><string>26.0</string>
</dict>
</plist>
"#
    )
}
