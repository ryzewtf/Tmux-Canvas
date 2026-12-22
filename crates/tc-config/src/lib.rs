//! config.toml -> Config. Owned by T7.

mod layout;
pub use layout::*;

use std::path::{Path, PathBuf};
use tc_types::{Mods, Rgba, Theme};

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub terminal_font: String,
    /// Terminal text px at 100% zoom for a default-size session; `None` = follow the tile size.
    pub font_size: Option<f32>,
    pub theme: Theme,
    pub modifier: Mods,
    pub new_cols: u16,
    pub new_rows: u16,
    /// `[session] fit_to_tile`: the session takes its tile's shape (tmux sizes the window
    /// from the tile like any other client). False = tiles never size a session.
    pub fit_to_tile: bool,
    pub reduce_motion: bool,
    pub connect_timeout: u32,
    /// `[gpu] prefer = "high-performance"`: ask for the discrete GPU. Default false (the
    /// integrated GPU on laptops; a single-GPU machine uses its only GPU either way).
    pub gpu_high_performance: bool,
    /// `[hosts] exclude`: ssh config hosts never listed.
    pub exclude_hosts: Vec<String>,
    /// `[session] new_command`: the command a new session runs; `None` = the default shell.
    pub new_command: Option<String>,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            terminal_font: "monospace".into(),
            font_size: None,
            theme: Theme::default(),
            modifier: Mods {
                ctrl: true,
                alt: true,
                ..Default::default()
            },
            new_cols: 200,
            new_rows: 50,
            fit_to_tile: true,
            reduce_motion: false,
            connect_timeout: 5,
            gpu_high_performance: false,
            exclude_hosts: Vec::new(),
            new_command: None,
        }
    }
}

/// `<xdg or home/.config>/tmuxcanvas/config.toml`.
pub fn default_path_from(xdg_config_home: Option<&str>, home: &str) -> PathBuf {
    match xdg_config_home {
        Some(x) => PathBuf::from(x),
        None => Path::new(home).join(".config"),
    }
    .join("tmuxcanvas/config.toml")
}

pub fn default_path() -> PathBuf {
    // XDG spec: an empty XDG_CONFIG_HOME counts as unset.
    let xdg = std::env::var("XDG_CONFIG_HOME")
        .ok()
        .filter(|x| !x.is_empty());
    default_path_from(xdg.as_deref(), &std::env::var("HOME").unwrap_or_default())
}

/// Never fails: every bad piece falls back to its default and adds a warning.
pub fn parse(text: &str) -> (Config, Vec<String>) {
    let mut c = Config::default();
    let mut w = Vec::new();
    let root = match text.parse::<toml::Table>() {
        Ok(t) => t,
        Err(e) => {
            let line = e
                .span()
                .map(|s| text[..s.start].matches('\n').count() + 1)
                .unwrap_or(1);
            let msg = e.message().split_whitespace().collect::<Vec<_>>().join(" ");
            w.push(format!(
                "config.toml line {line}: {msg}; using all defaults"
            ));
            return (c, w);
        }
    };
    // Warnings follow the schema's section order, not the table's alphabetical one.
    const ORDER: [&str; 9] = [
        "font", "theme", "ui", "keys", "session", "motion", "ssh", "hosts", "gpu",
    ];
    let mut secs: Vec<_> = root.iter().collect();
    secs.sort_by_key(|(k, _)| ORDER.iter().position(|o| o == k).unwrap_or(ORDER.len()));
    for (sec, v) in secs {
        let Some(t) = v.as_table() else {
            w.push(format!("{sec}: expected a [{sec}] section; ignoring it"));
            continue;
        };
        for (key, v) in t {
            let name = format!("{sec}.{key}");
            let mut bad =
                |what: &str| w.push(format!("{name}: {v} is not {what}; using the default"));
            match (sec.as_str(), key.as_str()) {
                ("font", "terminal") => match v.as_str() {
                    Some(s) if !s.trim().is_empty() => c.terminal_font = s.into(),
                    _ => bad("a font family name"),
                },
                ("font", "size") => {
                    let f = v.as_float().or_else(|| v.as_integer().map(|i| i as f64));
                    match f.filter(|f| (6.0..=48.0).contains(f)) {
                        Some(f) => c.font_size = Some(f as f32),
                        None => bad("a number from 6 to 48"),
                    }
                }
                ("theme", "ansi") => match ansi(v) {
                    Some(a) => c.theme.ansi = a,
                    None => bad("a list of 16 colors like #RRGGBB"),
                },
                ("theme", _) => match theme_field(&mut c.theme, key) {
                    None => w.push(format!("unknown setting [{sec}] {key}")),
                    Some(f) => match v.as_str().and_then(Rgba::parse) {
                        Some(col) => *f = col,
                        None => bad("a color like #RRGGBB"),
                    },
                },
                ("keys", "modifier") => match v.as_str().and_then(parse_mods) {
                    Some(m) => c.modifier = m,
                    None => bad("a modifier like \"Ctrl+Alt\""),
                },
                ("session", "new_cols") => int(v, 20, 1000, &mut c.new_cols, &mut bad),
                ("session", "new_rows") => int(v, 5, 500, &mut c.new_rows, &mut bad),
                ("session", "fit_to_tile") => match v.as_bool() {
                    Some(b) => c.fit_to_tile = b,
                    None => bad("true or false"),
                },
                ("session", "new_command") => match v.as_str() {
                    Some(s) => c.new_command = (!s.trim().is_empty()).then(|| s.trim().into()),
                    None => bad("a command string like \"claude\""),
                },
                ("hosts", "exclude") => match strings(v) {
                    Some(p) => c.exclude_hosts = p,
                    None => bad("a list of host names like [\"github.com\", \"aur.*\"]"),
                },
                ("ssh", "connect_timeout") => int(v, 1, 60, &mut c.connect_timeout, &mut bad),
                ("motion", "reduce_motion") => match v.as_bool() {
                    Some(b) => c.reduce_motion = b,
                    None => bad("true or false"),
                },
                ("gpu", "prefer") => match v.as_str() {
                    Some("low-power") => c.gpu_high_performance = false,
                    Some("high-performance") => c.gpu_high_performance = true,
                    _ => bad("\"low-power\" or \"high-performance\""),
                },
                _ => w.push(format!("unknown setting [{sec}] {key}")),
            }
        }
    }
    (c, w)
}

/// Missing file -> defaults, no warnings.
pub fn load(path: &Path) -> (Config, Vec<String>) {
    match std::fs::read_to_string(path) {
        Ok(text) => parse(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Config::default(), vec![]),
        Err(e) => (
            Config::default(),
            vec![format!(
                "can't read {}: {e}; using all defaults",
                path.display()
            )],
        ),
    }
}

/// "Ctrl+Alt", "super+shift"; ctrl|control, alt, shift, super|logo|win.
pub fn parse_mods(s: &str) -> Option<Mods> {
    let mut m = Mods::default();
    for part in s.split('+') {
        match part.trim().to_ascii_lowercase().as_str() {
            "ctrl" | "control" => m.ctrl = true,
            "alt" => m.alt = true,
            "shift" => m.shift = true,
            "super" | "logo" | "win" => m.logo = true,
            _ => return None,
        }
    }
    Some(m)
}

fn theme_field<'a>(t: &'a mut Theme, name: &str) -> Option<&'a mut Rgba> {
    Some(match name {
        "void" => &mut t.void,
        "grid" => &mut t.grid,
        "surface" => &mut t.surface,
        "line" => &mut t.line,
        "text" => &mut t.text,
        "muted" => &mut t.muted,
        "ink" => &mut t.ink,
        "raised" => &mut t.raised,
        "hover" => &mut t.hover,
        "edge" => &mut t.edge,
        "soft" => &mut t.soft,
        "faint" => &mut t.faint,
        "asking" => &mut t.asking,
        "running" => &mut t.running,
        "working" => &mut t.working,
        "done" => &mut t.done,
        "error" => &mut t.error,
        "term_bg" => &mut t.term_bg,
        "term_fg" => &mut t.term_fg,
        _ => return None,
    })
}

fn ansi(v: &toml::Value) -> Option<[Rgba; 16]> {
    let cols = v
        .as_array()?
        .iter()
        .map(|c| c.as_str().and_then(Rgba::parse))
        .collect::<Option<Vec<_>>>()?;
    cols.try_into().ok()
}

fn strings(v: &toml::Value) -> Option<Vec<String>> {
    v.as_array()?
        .iter()
        .map(|p| p.as_str().map(Into::into))
        .collect()
}

fn int<T: TryFrom<i64>>(
    v: &toml::Value,
    lo: i64,
    hi: i64,
    out: &mut T,
    bad: &mut impl FnMut(&str),
) {
    let ok = v.as_integer().filter(|i| (lo..=hi).contains(i));
    match ok.and_then(|i| T::try_from(i).ok()) {
        Some(i) => *out = i,
        None => bad(&format!("a whole number from {lo} to {hi}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_fields_default_empty() {
        let c = Config::default();
        assert!(c.exclude_hosts.is_empty());
        assert_eq!(c.new_command, None);
    }

    #[test]
    fn hosts_exclude_and_new_command_parse() {
        let (c, w) =
            parse("[hosts]\nexclude=['github.com','aur.*']\n[session]\nnew_command='claude'\n");
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(c.exclude_hosts, ["github.com", "aur.*"]);
        assert_eq!(c.new_command.as_deref(), Some("claude"));
        let (c, w) = parse("[session]\nnew_command=''");
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(c.new_command, None);
        let (c, w) = parse("[hosts]\nexclude=3");
        assert!(c.exclude_hosts.is_empty());
        assert!(w[0].contains("hosts.exclude"), "{w:?}");
    }

    #[test]
    fn empty_is_default() {
        assert_eq!(parse(""), (Config::default(), vec![]));
    }
    #[test]
    fn missing_file_is_default() {
        assert_eq!(
            load(Path::new("/nonexistent/x.toml")),
            (Config::default(), vec![])
        );
    }
    #[test]
    fn full_file_parses() {
        let (c, w) = parse(
            "[font]\nterminal='Iosevka'\n[theme]\nasking='#FF0000'\n[keys]\nmodifier='Super+Shift'\n[session]\nnew_cols=120\nnew_rows=40\n[motion]\nreduce_motion=true\n[ssh]\nconnect_timeout=9\n",
        );
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(c.terminal_font, "Iosevka");
        assert_eq!(c.theme.asking, Rgba::hex(0xFF0000));
        assert_eq!(
            c.modifier,
            Mods {
                logo: true,
                shift: true,
                ..Default::default()
            }
        );
        assert_eq!(
            (c.new_cols, c.new_rows, c.reduce_motion, c.connect_timeout),
            (120, 40, true, 9)
        );
    }
    #[test]
    fn bad_value_falls_back_and_warns() {
        let (c, w) = parse("[theme]\nasking='#E8A9'\n[session]\nnew_cols=0\n");
        assert_eq!(c.theme.asking, Theme::default().asking);
        assert_eq!(c.new_cols, 200);
        assert_eq!(w.len(), 2);
        assert!(w[0].contains("theme.asking"));
    }
    #[test]
    fn edge_and_faint_colors_parse() {
        let (c, w) = parse("[theme]\nedge='#333333'\nfaint='#777777'\n");
        assert_eq!(
            (c.theme.edge, c.theme.faint),
            (Rgba::hex(0x333333), Rgba::hex(0x777777))
        );
        assert!(w.is_empty(), "{w:?}");
    }
    #[test]
    fn font_size_parses_and_validates() {
        assert_eq!(
            parse("[font]\nsize=14\n"),
            (
                Config {
                    font_size: Some(14.0),
                    ..Config::default()
                },
                vec![]
            )
        );
        assert_eq!(parse("[font]\nsize=13.5\n").0.font_size, Some(13.5));
        let (c, w) = parse("[font]\nsize=2\n");
        assert_eq!(c.font_size, None);
        assert!(w[0].contains("font.size"), "{w:?}");
        assert_eq!(parse("[font]\nsize='big'\n").0.font_size, None);
        assert_eq!(parse("").0.font_size, None);
    }
    #[test]
    fn fit_to_tile_parses_and_validates() {
        assert!(Config::default().fit_to_tile);
        assert!(!parse("[session]\nfit_to_tile=false\n").0.fit_to_tile);
        let (c, w) = parse("[session]\nfit_to_tile='no'\n");
        assert!(c.fit_to_tile);
        assert!(w[0].contains("session.fit_to_tile"), "{w:?}");
    }
    #[test]
    fn gpu_prefer_parses_and_validates() {
        assert!(!Config::default().gpu_high_performance);
        let (c, w) = parse("[gpu]\nprefer='high-performance'\n");
        assert!(c.gpu_high_performance && w.is_empty(), "{w:?}");
        let (c, w) = parse("[gpu]\nprefer='low-power'\n");
        assert!(!c.gpu_high_performance && w.is_empty(), "{w:?}");
        let (c, w) = parse("[gpu]\nprefer='nvidia'\n");
        assert!(!c.gpu_high_performance);
        assert!(w[0].contains("gpu.prefer"), "{w:?}");
    }
    #[test]
    fn syntax_error_gives_defaults() {
        let (c, w) = parse("[font\n");
        assert_eq!(c, Config::default());
        assert!(w[0].contains("line 1"));
    }
    #[test]
    fn unknown_key_warns() {
        let (_, w) = parse("[keys]\nfoo=1\n");
        assert_eq!(w, ["unknown setting [keys] foo"]);
    }
    #[test]
    fn mods_parse() {
        assert_eq!(
            parse_mods("ctrl+alt"),
            Some(Mods {
                ctrl: true,
                alt: true,
                ..Default::default()
            })
        );
        assert_eq!(
            parse_mods("Control + Win"),
            Some(Mods {
                ctrl: true,
                logo: true,
                ..Default::default()
            })
        );
        assert_eq!(parse_mods("Hyper"), None);
        assert_eq!(parse_mods(""), None);
    }
    #[test]
    fn xdg_path() {
        assert_eq!(
            default_path_from(Some("/x"), "/home/u"),
            PathBuf::from("/x/tmuxcanvas/config.toml")
        );
        assert_eq!(
            default_path_from(None, "/home/u"),
            PathBuf::from("/home/u/.config/tmuxcanvas/config.toml")
        );
    }
}
