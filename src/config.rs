use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub overwrite: bool,
    pub only_if_smaller: bool,
    pub colors: u32,
    pub dithering: bool,
    pub output_dir: String,
    pub backup_before_overwrite: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            overwrite: true,
            only_if_smaller: true,
            colors: 256,
            dithering: true,
            output_dir: String::new(),
            backup_before_overwrite: false,
        }
    }
}

impl Settings {
    pub fn parse(input: &str) -> Self {
        let mut s = Self::default();
        for line in input.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { continue; };
            let k = k.trim();
            let v = v.trim();
            match k {
                "overwrite" => s.overwrite = v == "true",
                "only_if_smaller" => s.only_if_smaller = v == "true",
                "colors" => {
                    if let Ok(n) = v.parse::<u32>() {
                        s.colors = n.clamp(2, 256);
                    }
                }
                "dithering" => s.dithering = v == "true",
                "output_dir" => s.output_dir = v.to_string(),
                "backup_before_overwrite" => s.backup_before_overwrite = v == "true",
                _ => {}
            }
        }
        s
    }

    pub fn serialize(&self) -> String {
        format!(
            "overwrite={}\nonly_if_smaller={}\ncolors={}\ndithering={}\noutput_dir={}\nbackup_before_overwrite={}\n",
            self.overwrite,
            self.only_if_smaller,
            self.colors,
            self.dithering,
            self.output_dir,
            self.backup_before_overwrite
        )
    }
}

pub fn config_path() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return Some(PathBuf::from(xdg).join("oopng").join("settings.conf"));
        }
    }
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config").join("oopng").join("settings.conf"))
}

pub fn load_settings() -> Settings {
    let Some(path) = config_path() else { return Settings::default(); };
    match std::fs::read_to_string(path) {
        Ok(s) => Settings::parse(&s),
        Err(_) => Settings::default(),
    }
}

pub fn save_settings(settings: &Settings) -> Result<(), String> {
    let Some(path) = config_path() else { return Err("no config path".to_string()); };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(path, settings.serialize()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::Settings;

    #[test]
    fn settings_round_trip() {
        let s = Settings {
            overwrite: false,
            only_if_smaller: false,
            colors: 64,
            dithering: false,
            output_dir: "/tmp/out".to_string(),
            backup_before_overwrite: true,
        };
        let parsed = Settings::parse(&s.serialize());
        assert_eq!(parsed, s);
    }

    #[test]
    fn settings_parse_ignores_malformed_lines() {
        let parsed = Settings::parse("garbage\ncolors=128\noverwrite=false\nbad=");
        assert_eq!(parsed.colors, 128);
        assert!(!parsed.overwrite);
        assert!(parsed.only_if_smaller);
    }

    #[test]
    fn settings_parse_clamps_colors() {
        let parsed = Settings::parse("colors=999\n");
        assert_eq!(parsed.colors, 256);
        let parsed = Settings::parse("colors=1\n");
        assert_eq!(parsed.colors, 2);
    }
}
