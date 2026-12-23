//! UI settings in `ui.conf` in [`dir`], plain `key=value` lines. Unknown
//! keys are ignored; a missing or broken file gives the defaults.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub rom: Option<PathBuf>,
    /// Where the file browser starts.
    pub last_dir: Option<PathBuf>,
    /// Window scale: 1, 2, 4 or 8.
    pub scale: u32,
    /// Show the status bar while running.
    pub status: bool,
    pub sound: bool,
    /// Frame-rate cap: one of [`FPS_CAPS`]; 60 is the NES's real speed and
    /// 0 is no cap.
    pub fps_cap: u32,
    /// How the picture is upscaled.
    pub filter: crate::video::Filter,
    /// Games booted lately, newest first (at most [`RECENT`]).
    pub recent: Vec<PathBuf>,
}

/// How many recent games are remembered.
pub const RECENT: usize = 5;

/// The caps the pause menu cycles through, in order.
pub const FPS_CAPS: [u32; 5] = [60, 120, 240, 0, 30];

impl Config {
    /// The cap as frames per second for [`crate::pace::Pacer`] (0 = none).
    pub fn fps(&self) -> f64 {
        match self.fps_cap {
            60 => crate::pace::NES_FPS,
            n => n as f64,
        }
    }

    pub fn next_fps_cap(&self) -> u32 {
        let i = FPS_CAPS.iter().position(|&c| c == self.fps_cap).unwrap_or(0);
        FPS_CAPS[(i + 1) % FPS_CAPS.len()]
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            rom: None,
            last_dir: None,
            scale: 1,
            status: true,
            sound: true,
            fps_cap: 60,
            filter: crate::video::Filter::Nearest,
            recent: Vec::new(),
        }
    }
}

/// Where settings, saved states, screenshots and recordings live:
/// `%LOCALAPPDATA%\eznes` on Windows (states are too big to roam),
/// `$XDG_CONFIG_HOME/eznes` or `~/.config/eznes` elsewhere.
pub fn dir() -> PathBuf {
    dir_from(cfg!(windows), |name| std::env::var_os(name))
}

fn dir_from(windows: bool, var: impl Fn(&str) -> Option<OsString>) -> PathBuf {
    // An empty variable counts as unset (XDG base directory rules).
    let path = |name| var(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = if windows {
        path("LOCALAPPDATA").or_else(|| Some(path("USERPROFILE")?.join("AppData/Local")))
    } else {
        path("XDG_CONFIG_HOME").or_else(|| Some(path("HOME")?.join(".config")))
    };
    base.unwrap_or_else(|| PathBuf::from(".")).join("eznes")
}

/// Write a file, and its directory if need be, so that a crash or a full
/// disk part-way leaves the old one whole: the new bytes go beside it and
/// take its name once they are on the disk.
pub fn write_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    let r = std::fs::File::create(&part)
        .and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all()))
        .and_then(|()| std::fs::rename(&part, path));
    if r.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    r
}

impl Config {
    pub fn parse(text: &str) -> Self {
        let mut c = Self::default();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let (k, v) = (k.trim(), v.trim());
            let path = || (!v.is_empty()).then(|| PathBuf::from(v));
            match k {
                "rom" => c.rom = path(),
                "last_dir" => c.last_dir = path(),
                "scale" => {
                    if let Ok(s) = v.parse::<u32>()
                        && matches!(s, 1 | 2 | 4 | 8)
                    {
                        c.scale = s;
                    }
                }
                "status" => c.status = v != "0",
                "sound" => c.sound = v != "0",
                // Older files stored an on/off switch: 1 = real time.
                "frame_cap" => {
                    c.fps_cap = match v.parse::<u32>() {
                        Ok(1) => 60,
                        Ok(n) if FPS_CAPS.contains(&n) => n,
                        _ => c.fps_cap,
                    }
                }
                "filter" => {
                    if let Some(f) = crate::video::Filter::from_name(v) {
                        c.filter = f;
                    }
                }
                "recent" => {
                    if let Some(p) = path()
                        && c.recent.len() < RECENT
                        && !c.recent.contains(&p)
                    {
                        c.recent.push(p);
                    }
                }
                _ => {}
            }
        }
        c
    }

    pub fn serialize(&self) -> String {
        let p = |o: &Option<PathBuf>| {
            o.as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default()
        };
        let mut text = format!(
            "# eznes UI settings\nrom={}\nlast_dir={}\nscale={}\nstatus={}\n\
             sound={}\nframe_cap={}\nfilter={}\n",
            p(&self.rom),
            p(&self.last_dir),
            self.scale,
            u8::from(self.status),
            u8::from(self.sound),
            self.fps_cap,
            self.filter.name()
        );
        for r in &self.recent {
            text.push_str(&format!("recent={}\n", r.display()));
        }
        text
    }

    /// Put `rom` at the front of the recent list.
    pub fn remember(&mut self, rom: &Path) {
        self.recent.retain(|r| r != rom);
        self.recent.insert(0, rom.to_path_buf());
        self.recent.truncate(RECENT);
    }

    pub fn load_from(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        write_file(path, self.serialize().as_bytes())
    }

    pub fn load() -> Self {
        Self::load_from(&dir().join("ui.conf"))
    }

    pub fn save(&self) -> std::io::Result<()> {
        self.save_to(&dir().join("ui.conf"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_directory_follows_the_system() {
        let env = |set: &'static [(&str, &str)]| {
            move |name: &str| {
                let v = set.iter().find(|(n, _)| *n == name);
                v.map(|(_, v)| OsString::from(v))
            }
        };
        let all = env(&[
            ("HOME", "/h"),
            ("XDG_CONFIG_HOME", "/x"),
            ("LOCALAPPDATA", "/l"),
            ("USERPROFILE", "/u"),
        ]);
        assert_eq!(dir_from(true, all), Path::new("/l/eznes"));
        assert_eq!(dir_from(false, all), Path::new("/x/eznes"));
        let few = env(&[
            ("HOME", "/h"),
            ("XDG_CONFIG_HOME", ""),
            ("USERPROFILE", "/u"),
        ]);
        assert_eq!(dir_from(true, few), Path::new("/u/AppData/Local/eznes"));
        assert_eq!(dir_from(false, few), Path::new("/h/.config/eznes"));
        assert_eq!(dir_from(true, env(&[])), Path::new("./eznes"));
    }

    #[test]
    fn a_failed_write_keeps_the_old_file() {
        let root = std::env::temp_dir().join(format!("eznes-write-{}", std::process::id()));
        let file = root.join("deep/a.state");
        write_file(&file, b"old").unwrap();
        write_file(&file, b"new").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"new");
        let names = || std::fs::read_dir(root.join("deep")).unwrap().count();
        assert_eq!(names(), 1, "nothing left beside it");
        // The new bytes cannot be written: their place is taken.
        std::fs::create_dir(root.join("deep/a.state.part")).unwrap();
        assert!(write_file(&file, b"lost").is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"new");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn round_trips_and_ignores_junk() {
        let c = Config {
            rom: Some("/g/game.nes".into()),
            last_dir: None,
            scale: 2,
            status: false,
            sound: false,
            fps_cap: 0,
            filter: crate::video::Filter::Fsr,
            recent: vec!["/g/game.nes".into(), "/g/other.nes".into()],
        };
        assert_eq!(Config::parse(&c.serialize()), c);
        let d = Config::parse("scale=3\nnonsense\nfoo=bar\nstatus=1");
        assert_eq!(d.scale, 1, "only 1, 2, 4 and 8 are valid scales");
        assert!(d.status && d.sound && d.fps_cap == 60);
    }

    #[test]
    fn frame_cap_reads_old_switches_and_new_rates() {
        assert_eq!(Config::parse("frame_cap=1").fps_cap, 60);
        assert_eq!(Config::parse("frame_cap=0").fps_cap, 0);
        assert_eq!(Config::parse("frame_cap=240").fps_cap, 240);
        assert_eq!(Config::parse("frame_cap=77").fps_cap, 60, "unknown rates keep the default");
        let mut c = Config::default();
        let mut seen = vec![];
        for _ in 0..FPS_CAPS.len() {
            seen.push(c.fps_cap);
            c.fps_cap = c.next_fps_cap();
        }
        assert_eq!(seen, FPS_CAPS);
        assert_eq!(c.fps_cap, 60);
    }

    #[test]
    fn recent_games_keep_order_and_limit() {
        let mut c = Config::default();
        for name in ["a", "b", "c", "a", "d", "e", "f"] {
            c.remember(Path::new(name));
        }
        let names: Vec<_> = c.recent.iter().map(|p| p.to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["f", "e", "d", "a", "c"]);
        assert_eq!(Config::parse(&c.serialize()).recent, c.recent);
    }

    #[test]
    fn filter_round_trips_and_ignores_unknown_names() {
        use crate::video::Filter;
        assert_eq!(Config::parse("filter=xbr").filter, Filter::Xbr);
        assert_eq!(Config::parse("filter=hq9x").filter, Filter::Nearest);
        let c = Config { filter: Filter::Crt, ..Config::default() };
        assert_eq!(Config::parse(&c.serialize()).filter, Filter::Crt);
    }
}
