use std::fs;
use std::path::Path;

pub fn warn_if_running() {
    if is_running(Path::new("/proc")) {
        eprintln!(
            "trgbd: warning: OpenRGB is running; OpenRGB and trgbd can both write to the controller"
        );
    }
}

fn is_running(proc_root: &Path) -> bool {
    let Ok(entries) = fs::read_dir(proc_root) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name();
        name.to_str()
            .is_some_and(|name| !name.is_empty() && name.bytes().all(|c| c.is_ascii_digit()))
            && fs::read_to_string(entry.path().join("comm"))
                .is_ok_and(|name| name.trim().eq_ignore_ascii_case("openrgb"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_process_names_but_not_unrelated_files_or_wrappers() {
        let dir = tempfile::tempdir().unwrap();
        for (entry, command) in [("not-a-pid", "openrgb\n"), ("42", "openrgb-launcher\n")] {
            let path = dir.path().join(entry);
            fs::create_dir(&path).unwrap();
            fs::write(path.join("comm"), command).unwrap();
        }
        assert!(!is_running(dir.path()));
        fs::write(dir.path().join("42/comm"), "OpenRGB\n").unwrap();
        assert!(is_running(dir.path()));
    }
}
