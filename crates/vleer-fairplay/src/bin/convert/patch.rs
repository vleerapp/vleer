use std::collections::BTreeMap;

use capstone::prelude::*;

use crate::macho::Platform;

const PAGE: u64 = 0x4000;

pub const HEADER: u64 = PAGE;

pub const GLUE_SLOT: u64 = 0x30;
pub const GLUE_SYSCALL: u64 = 0x38;

#[derive(Clone, Copy)]
pub struct Load {
    pub vaddr: u64,
    pub offset: u64,
    pub filesz: u64,
    pub memsz: u64,
    pub flags: u32,
}

pub struct Patched {
    pub image: Vec<u8>,
    pub trampolines: Vec<u8>,

    pub base: u64,

    pub data: u64,
    pub glue: u64,
    pub summary: String,
}

pub fn patch(elf: &[u8], platform: Platform, x18: bool) -> Result<Patched, String> {
    let (loads, text) = parse(elf)?;
    let top = loads.iter().map(|l| l.vaddr + l.memsz).max().unwrap_or(0);
    let filled = loads.iter().map(|l| l.vaddr + l.filesz).max().unwrap_or(0);
    let mut image = vec![0u8; filled as usize];
    for load in &loads {
        let from = elf
            .get(load.offset as usize..(load.offset + load.filesz) as usize)
            .ok_or("a segment runs past the end of the file")?;
        image[load.vaddr as usize..(load.vaddr + load.filesz) as usize].copy_from_slice(from);
    }

    let disassembler = Disassembler::new()?;
    let mut sites = BTreeMap::new();
    if let Some((start, size)) = text {
        disassembler.sites(&image, start, size, x18, &mut sites)?;
    }

    let shift = (0..4)
        .map(|pages| pages * 0x1000)
        .find(|&shift| {
            let writable = loads.iter().filter(|l| l.flags & 2 != 0);
            let first = writable.clone().map(|l| (l.vaddr + shift) / PAGE).min();
            loads
                .iter()
                .filter(|l| l.flags & 1 != 0)
                .all(|l| first.is_none_or(|first| (l.vaddr + l.memsz + shift - 1) / PAGE < first))
        })
        .ok_or("code and data cannot be put on separate 16 KB pages")?;

    let mut layout = Layout {
        base: HEADER + shift,
        glue: 0,
        platform,
    };
    let size: u64 = sites
        .iter()
        .map(|(&at, site)| {
            trampoline(&disassembler, &layout, HEADER, at, site).map(|code| code.len() as u64 * 4)
        })
        .sum::<Result<u64, String>>()?;
    layout.base = (HEADER + size).next_multiple_of(PAGE) + shift;
    let data = loads
        .iter()
        .filter(|l| l.flags & 2 != 0)
        .map(|l| (layout.base + l.vaddr) / PAGE * PAGE)
        .min()
        .unwrap_or((layout.base + top).next_multiple_of(PAGE));
    layout.glue = (layout.base + top).next_multiple_of(PAGE);

    let mut trampolines = Vec::new();
    let (mut registers, mut threads, mut calls) = (0usize, 0usize, 0usize);
    for (&at, site) in &sites {
        let here = layout.base + at;
        let word = if let Site::Thread(rd) = site {
            threads += 1;
            adrp(*rd, here, layout.glue)
        } else {
            match site {
                Site::Call => calls += 1,
                _ => registers += 1,
            }
            let start = HEADER + trampolines.len() as u64;
            for word in trampoline(&disassembler, &layout, start, at, site)? {
                trampolines.extend_from_slice(&word.to_le_bytes());
            }
            branch(here, start)
        };
        image[at as usize..at as usize + 4].copy_from_slice(&word.to_le_bytes());
    }
    if trampolines.len() as u64 != size {
        return Err("trampolines changed size between passes".into());
    }

    Ok(Patched {
        image,
        trampolines,
        base: layout.base,
        data,
        glue: layout.glue,
        summary: format!("x18 {registers:6}  thread {threads:6}  syscall {calls:3}"),
    })
}

enum Site {
    Thread(u32),
    Call,
    Register(Instruction),
}

#[derive(Clone)]
struct Instruction {
    word: u32,
    mnemonic: String,
    operands: String,
}

struct Layout {
    base: u64,
    glue: u64,
    platform: Platform,
}

struct Disassembler(Capstone);

impl Disassembler {
    fn new() -> Result<Disassembler, String> {
        let mut capstone = Capstone::new()
            .arm64()
            .mode(arch::arm64::ArchMode::Arm)
            .build()
            .map_err(|e| e.to_string())?;
        capstone.set_skipdata(true).map_err(|e| e.to_string())?;
        Ok(Disassembler(capstone))
    }

    fn one(&self, word: u32, at: u64) -> Option<Instruction> {
        let found = self.0.disasm_count(&word.to_le_bytes(), at, 1).ok()?;
        let first = found.iter().next()?;
        Some(Instruction {
            word,
            mnemonic: first.mnemonic()?.to_owned(),
            operands: first.op_str().unwrap_or_default().to_owned(),
        })
    }

    fn sites(
        &self,
        image: &[u8],
        start: u64,
        size: u64,
        x18: bool,
        sites: &mut BTreeMap<u64, Site>,
    ) -> Result<(), String> {
        let end = (start + size).min(image.len() as u64);
        for chunk in (start..end).step_by(0x4000) {
            let bytes = &image[chunk as usize..(chunk + 0x4000).min(end) as usize];
            let found = self.0.disasm_all(bytes, chunk).map_err(|e| e.to_string())?;
            for instruction in found.iter() {
                let mnemonic = instruction.mnemonic().unwrap_or_default();
                let operands = instruction.op_str().unwrap_or_default();
                let thread = operands.contains("tpidr_el0");
                if mnemonic != "svc" && !thread && !(x18 && uses_x18(operands)) {
                    continue;
                }
                let at = instruction.address();
                let word = u32::from_le_bytes(
                    image[at as usize..at as usize + 4]
                        .try_into()
                        .expect("four bytes"),
                );
                let site = if mnemonic == "svc" {
                    Site::Call
                } else if mnemonic == "msr" && thread {
                    return Err(format!("{at:x} writes the thread register"));
                } else if mnemonic == "mrs" && thread && word & 31 != 18 {
                    Site::Thread(word & 31)
                } else {
                    Site::Register(Instruction {
                        word,
                        mnemonic: mnemonic.to_owned(),
                        operands: operands.to_owned(),
                    })
                };
                sites.insert(at, site);
            }
        }
        Ok(())
    }

    fn renamed(&self, instruction: &Instruction, at: u64, scratch: u32) -> Result<u32, String> {
        let wanted = rename(&instruction.operands, scratch);
        let fields: Vec<u32> = [0, 5, 10, 16]
            .into_iter()
            .filter(|&bit| instruction.word >> bit & 31 == 18)
            .collect();
        for chosen in 1..1u32 << fields.len() {
            let mut word = instruction.word;
            for (index, &bit) in fields.iter().enumerate() {
                if chosen >> index & 1 == 1 {
                    word = word & !(31 << bit) | scratch << bit;
                }
            }
            if self
                .one(word, at)
                .is_some_and(|new| new.mnemonic == instruction.mnemonic && new.operands == wanted)
            {
                return Ok(word);
            }
        }
        Err(format!(
            "{at:x}: cannot rename x18 in {} {}",
            instruction.mnemonic, instruction.operands
        ))
    }
}

fn uses_x18(operands: &str) -> bool {
    registers(operands).any(|number| number == 18)
}

fn registers(operands: &str) -> impl Iterator<Item = u32> + '_ {
    operands
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter_map(|token| token.strip_prefix(['x', 'w'])?.parse().ok())
}

fn rename(operands: &str, scratch: u32) -> String {
    let mut out = String::new();
    let mut token = String::new();
    for c in operands.chars().chain(std::iter::once('\0')) {
        if c.is_ascii_alphanumeric() {
            token.push(c);
            continue;
        }
        match token.as_str() {
            "x18" => out.push_str(&format!("x{scratch}")),
            "w18" => out.push_str(&format!("w{scratch}")),
            other => out.push_str(other),
        }
        token.clear();
        if c != '\0' {
            out.push(c);
        }
    }
    out
}

fn number(text: &str) -> Option<i64> {
    let text = text.trim().trim_start_matches('#');
    let (negative, text) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let value = match text.strip_prefix("0x") {
        Some(hex) => u64::from_str_radix(hex, 16).ok()? as i64,
        None => text.parse().ok()?,
    };
    Some(if negative { -value } else { value })
}

fn last_number(operands: &str) -> Option<i64> {
    number(operands.rsplit(", ").next()?)
}

fn stack_move(instruction: &Instruction) -> Result<i64, String> {
    let operands = &instruction.operands;
    let unknown = || format!("moves the stack: {} {operands}", instruction.mnemonic);
    if let Some(rest) = operands.split_once("[sp").map(|(_, rest)| rest) {
        if let Some(post) = rest.strip_prefix("], ") {
            return number(post).ok_or_else(unknown);
        }
        if let Some(pre) = rest.strip_suffix("]!") {
            return number(pre.trim_start_matches(", ")).ok_or_else(unknown);
        }
    }
    if operands.starts_with("sp,") || operands.starts_with("wsp,") {
        let parts: Vec<&str> = operands.split(", ").collect();
        return match (instruction.mnemonic.as_str(), parts.as_slice()) {
            ("add", ["sp", "sp", by]) => number(by).ok_or_else(unknown),
            ("sub", ["sp", "sp", by]) => number(by).map(|by| -by).ok_or_else(unknown),
            _ => Err(unknown()),
        };
    }
    Ok(0)
}

fn branch(from: u64, to: u64) -> u32 {
    0x1400_0000 | ((to.wrapping_sub(from) >> 2) as u32 & 0x03ff_ffff)
}

fn adrp(rd: u32, at: u64, target: u64) -> u32 {
    let pages = ((target >> 12) as i64 - (at >> 12) as i64) as u32;
    0x9000_0000 | (pages & 3) << 29 | (pages >> 2 & 0x7ffff) << 5 | rd
}

fn add_low(rd: u32, target: u64) -> u32 {
    0x9100_0000 | ((target & 0xfff) as u32) << 10 | rd << 5 | rd
}

fn pair(load: bool, first: u32, second: u32, offset: i64) -> u32 {
    let base = if load { 0xa940_0000 } else { 0xa900_0000 };
    base | ((offset / 8) as u32 & 0x7f) << 15 | second << 10 | 31 << 5 | first
}

fn load(rt: u32, rn: u32, offset: u64) -> u32 {
    0xf940_0000 | ((offset / 8) as u32) << 10 | rn << 5 | rt
}

fn store(rt: u32, rn: u32, offset: u64) -> u32 {
    0xf900_0000 | ((offset / 8) as u32) << 10 | rn << 5 | rt
}

fn slot_address(layout: &Layout, code: &mut Vec<u32>, start: u64, address: u32, spare: u32) {
    match layout.platform {
        Platform::LinuxTest => code.push(0xd53b_d040 | address),
        _ => {
            code.push(0xd53b_d060 | address);
            code.push(0x927d_f000 | address << 5 | address);
        }
    }
    let here = start + code.len() as u64 * 4;
    code.push(adrp(spare, here, layout.glue));
    code.push(load(spare, spare, GLUE_SLOT));
    code.push(0x8b00_0000 | spare << 16 | address << 5 | address);
}

fn trampoline(
    disassembler: &Disassembler,
    layout: &Layout,
    start: u64,
    at: u64,
    site: &Site,
) -> Result<Vec<u32>, String> {
    let back = layout.base + at + 4;
    let instruction = match site {
        Site::Thread(_) => return Ok(Vec::new()),
        Site::Call => return Ok(system_call(layout, start, back)),
        Site::Register(instruction) => instruction,
    };
    let taken: Vec<u32> = registers(&instruction.operands).collect();
    let mut free = [16, 15, 14, 13, 12, 11, 10, 9]
        .into_iter()
        .filter(|r| !taken.contains(r));
    let (address, value) = (
        free.next().ok_or("no free register")?,
        free.next().ok_or("no free register")?,
    );

    let mnemonic = instruction.mnemonic.as_str();
    let branches = matches!(mnemonic, "br" | "blr");
    let moved = if branches {
        0
    } else {
        stack_move(instruction)?
    };

    let slot: i64 = if (-128..=-97).contains(&moved) {
        -64
    } else {
        -112
    };

    let mut code = Vec::new();
    let here = |code: &Vec<u32>| start + code.len() as u64 * 4;
    code.push(pair(false, address, value, slot));
    slot_address(layout, &mut code, start, address, value);
    let restore = pair(true, address, value, slot - moved);
    if !(-512..=504).contains(&(slot - moved)) {
        return Err(format!("{at:x} moves the stack too far"));
    }

    match mnemonic {
        "br" | "blr" => {
            code.push(load(17, address, 0));
            code.push(restore);
            if mnemonic == "blr" {
                let from = here(&code);
                code.push(adrp(30, from, back));
                code.push(add_low(30, back));
            }
            code.push(0xd61f_0000 | 17 << 5);
        }
        "cbz" | "cbnz" | "tbz" | "tbnz" => {
            let target = layout.base
                + last_number(&instruction.operands).ok_or("unreadable branch target")? as u64;
            code.push(load(value, address, 0));

            let mask: u32 = if mnemonic.starts_with('c') {
                0x7ffff
            } else {
                0x3fff
            };
            code.push(instruction.word & !(mask << 5) & !31 | 3 << 5 | value);
            code.push(restore);
            let from = here(&code);
            code.push(branch(from, back));
            code.push(restore);
            let from = here(&code);
            code.push(branch(from, target));
        }
        "adr" | "adrp" => {
            let target = layout.base
                + last_number(&instruction.operands).ok_or("unreadable address")? as u64;
            let from = here(&code);
            code.push(adrp(value, from, target));
            if mnemonic == "adr" {
                code.push(add_low(value, target));
            }
            code.push(store(value, address, 0));
            code.push(restore);
            let from = here(&code);
            code.push(branch(from, back));
        }
        "mrs" => {
            let from = here(&code);
            code.push(adrp(value, from, layout.glue));
            code.push(store(value, address, 0));
            code.push(restore);
            let from = here(&code);
            code.push(branch(from, back));
        }
        _ if mnemonic.starts_with("ldr") && !instruction.operands.contains('[') => {
            return Err(format!("{at:x}: x18 loaded from a literal"));
        }
        _ => {
            code.push(load(value, address, 0));
            code.push(disassembler.renamed(instruction, at, value)?);

            if !mnemonic.starts_with("ldx") && !mnemonic.starts_with("ldax") {
                code.push(store(value, address, 0));
            }
            code.push(restore);
            let from = here(&code);
            code.push(branch(from, back));
        }
    }
    Ok(code)
}

fn system_call(layout: &Layout, start: u64, back: u64) -> Vec<u32> {
    const FRAME: u32 = 576;
    let mut code = vec![0xd100_03ff | FRAME << 10];

    let gp = |load: bool, code: &mut Vec<u32>| {
        for first in (0..18).step_by(2) {
            code.push(pair(load, first, first + 1, i64::from(first) * 8));
        }
        code.push(pair(load, 29, 30, 144));
    };
    let vectors = |load: bool, code: &mut Vec<u32>| {
        let base: u32 = if load { 0x3dc0_0000 } else { 0x3d80_0000 };
        for (index, register) in (0..8).chain(16..32).enumerate() {
            let offset = 176 + index as u32 * 16;
            code.push(base | (offset / 16) << 10 | 31 << 5 | register);
        }
    };
    gp(false, &mut code);
    code.push(0xd53b_4200 | 9);
    code.push(store(9, 31, 160));
    vectors(false, &mut code);
    code.push(0xaa08_03e0);
    code.push(0x9100_03e1);
    let from = start + code.len() as u64 * 4;
    code.push(adrp(9, from, layout.glue));
    code.push(load(9, 9, GLUE_SYSCALL));
    code.push(0xd63f_0000 | 9 << 5);
    code.push(store(0, 31, 0));
    vectors(true, &mut code);
    code.push(load(9, 31, 160));
    code.push(0xd51b_4200 | 9);
    gp(true, &mut code);
    code.push(0x9100_03ff | FRAME << 10);
    let from = start + code.len() as u64 * 4;
    code.push(branch(from, back));
    code
}

fn parse(elf: &[u8]) -> Result<(Vec<Load>, Option<(u64, u64)>), String> {
    let u16_at = |at: usize| Some(u16::from_le_bytes(elf.get(at..at + 2)?.try_into().ok()?));
    let u32_at = |at: usize| Some(u32::from_le_bytes(elf.get(at..at + 4)?.try_into().ok()?));
    let u64_at = |at: usize| Some(u64::from_le_bytes(elf.get(at..at + 8)?.try_into().ok()?));
    let read = || -> Option<(Vec<Load>, Option<(u64, u64)>)> {
        if elf.get(..5)? != b"\x7fELF\x02" || u16_at(18)? != 183 {
            return None;
        }
        let (headers, size, count) = (u64_at(32)? as usize, u16_at(54)?, u16_at(56)?);
        let mut loads = Vec::new();
        for index in 0..usize::from(count) {
            let at = headers + index * usize::from(size);
            if u32_at(at)? == 1 {
                loads.push(Load {
                    flags: u32_at(at + 4)?,
                    offset: u64_at(at + 8)?,
                    vaddr: u64_at(at + 16)?,
                    filesz: u64_at(at + 32)?,
                    memsz: u64_at(at + 40)?,
                });
            }
        }
        let (sections, size, count) = (u64_at(40)? as usize, u16_at(58)?, u16_at(60)?);
        let section = |index: u16| sections + usize::from(index) * usize::from(size);
        let names = u64_at(section(u16_at(62)?) + 24)? as usize;
        let text = (0..count).find_map(|index| {
            let at = section(index);
            let name = names + u32_at(at)? as usize;
            (elf.get(name..name + 6)? == b".text\0")
                .then(|| Some((u64_at(at + 16)?, u64_at(at + 32)?)))?
        });
        Some((loads, text))
    };
    read().ok_or_else(|| "not an arm64 library".to_owned())
}
