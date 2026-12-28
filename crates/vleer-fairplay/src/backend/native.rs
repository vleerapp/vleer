use std::ffi::{CStr, c_void};
use std::path::PathBuf;

use libloading::os::unix::{Library, RTLD_GLOBAL, RTLD_NOW};

const IN_DEPENDENCY_ORDER: [&str; 17] = [
    "libc++_shared.so",
    "libBlocksRuntime.so",
    "libdispatch.so",
    "libicudata_sv_apple.so",
    "libicuuc_sv_apple.so",
    "libicui18n_sv_apple.so",
    "libcurl.so",
    "libxml2.so",
    "libCoreFoundation.so",
    "libCoreADI.so",
    "libCoreFP.so",
    "libCoreLSKD.so",
    "libmediaplatform.so",
    "libstoreservicescore.so",
    "libdaapkit.so",
    "libmedialibrarycore.so",
    "libandroidappmusic.so",
];

#[derive(Debug, Clone)]
pub struct Layout {
    pub runtime: PathBuf,
}

pub struct Android {
    libraries: Vec<Library>,
}

impl Android {
    pub fn load(layout: &Layout) -> Result<Android, String> {
        let dir = layout.runtime.join("lib64");
        let mut libraries = Vec::new();
        for name in IN_DEPENDENCY_ORDER {
            let library = unsafe { Library::open(Some(dir.join(name)), RTLD_NOW | RTLD_GLOBAL) }
                .map_err(|e| format!("could not load {name}: {e}"))?;
            libraries.push(library);
        }
        Ok(Android { libraries })
    }

    pub unsafe fn symbol(&self, name: &CStr) -> Result<*mut c_void, String> {
        self.libraries
            .iter()
            .rev()
            .find_map(|library| {
                unsafe { library.get::<*mut c_void>(name.to_bytes_with_nul()) }
                    .ok()
                    .map(|symbol| *symbol)
                    .filter(|address| !address.is_null())
            })
            .ok_or_else(|| {
                format!(
                    "Apple's libraries have no {}; set up Apple Music playback again",
                    name.to_string_lossy()
                )
            })
    }
}
