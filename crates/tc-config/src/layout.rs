//! layout.toml: where the user left the canvas (camera, tile order, scales, free spots, hidden).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tc_types::{Camera, Vec2};
use toml::{Table, Value};

#[derive(Clone, Debug, PartialEq)]
pub struct SavedLayout {
    pub camera: Option<Camera>,
    pub cell_scale: f32,
    pub hosts: BTreeMap<String, SavedHost>,
}

impl Default for SavedLayout {
    fn default() -> SavedLayout {
        SavedLayout {
            camera: None,
            cell_scale: 1.0,
            hosts: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SavedHost {
    /// Session names, grid order.
    pub order: Vec<String>,
    pub tiles: BTreeMap<String, SavedTile>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SavedTile {
    pub pos: Option<Vec2>,
    pub scale: Option<f32>,
    pub hidden: bool,
}

/// `<xdg state or home/.local/state>/tmuxcanvas/layout[-socket].toml`; `/` in the socket becomes `_`.
pub fn layout_path_from(xdg_state_home: Option<&str>, home: &str, socket: Option<&str>) -> PathBuf {
    let name = match socket {
        Some(s) => format!("layout-{}.toml", s.replace('/', "_")),
        None => "layout.toml".into(),
    };
    match xdg_state_home {
        Some(x) => PathBuf::from(x),
        None => Path::new(home).join(".local/state"),
    }
    .join("tmuxcanvas")
    .join(name)
}

pub fn layout_path(socket: Option<&str>) -> PathBuf {
    // XDG spec: an empty XDG_STATE_HOME counts as unset.
    let xdg = std::env::var("XDG_STATE_HOME")
        .ok()
        .filter(|x| !x.is_empty());
    layout_path_from(
        xdg.as_deref(),
        &std::env::var("HOME").unwrap_or_default(),
        socket,
    )
}

/// `path` plus a suffix: layout.toml -> layout.toml.bad.
fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    s.into()
}

/// `None` layout = don't save this run (the file couldn't be read or set aside, so it must
/// not be overwritten). Bad values are dropped one by one with a single warning.
pub fn load_layout(path: &Path) -> (Option<SavedLayout>, Option<String>) {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return (Some(SavedLayout::default()), None);
        }
        Err(e) => {
            let w = format!("can't read {}: {e}; layout won't be saved", path.display());
            return (None, Some(w));
        }
    };
    let root = match text.parse::<Table>() {
        Ok(t) => t,
        Err(e) => {
            let bad = beside(path, ".bad");
            let msg = e.message().split_whitespace().collect::<Vec<_>>().join(" ");
            return match std::fs::rename(path, &bad) {
                Ok(()) => (
                    Some(SavedLayout::default()),
                    Some(format!(
                        "{}: {msg}; kept as {}, starting with the default layout",
                        path.display(),
                        bad.display()
                    )),
                ),
                Err(re) => (
                    None,
                    Some(format!(
                        "{}: {msg}; can't set it aside ({re}); layout won't be saved",
                        path.display()
                    )),
                ),
            };
        }
    };
    let mut bad = false;
    let l = from_table(&root, &mut bad);
    let w = bad.then(|| {
        format!(
            "{}: some values were invalid and were dropped",
            path.display()
        )
    });
    (Some(l), w)
}

const BIG: f64 = f32::MAX as f64;

/// A number (float or integer) inside lo..=hi; NaN and infinities never are.
fn num(v: &Value, lo: f64, hi: f64) -> Option<f32> {
    let f = v.as_float().or_else(|| v.as_integer().map(|i| i as f64))?;
    (lo..=hi).contains(&f).then_some(f as f32)
}

/// Absent = `None` silently; present but rejected by `f` = `None` and `bad`.
fn field<'a, T>(
    t: &'a Table,
    k: &str,
    bad: &mut bool,
    f: impl Fn(&'a Value) -> Option<T>,
) -> Option<T> {
    let r = f(t.get(k)?);
    *bad |= r.is_none();
    r
}

fn from_table(root: &Table, bad: &mut bool) -> SavedLayout {
    let mut l = SavedLayout {
        cell_scale: field(root, "cell_scale", bad, |v| num(v, 0.01, 100.0)).unwrap_or(1.0),
        ..Default::default()
    };
    if let Some(c) = field(root, "camera", bad, |v| v.as_table()) {
        let x = field(c, "x", bad, |v| num(v, -BIG, BIG));
        let y = field(c, "y", bad, |v| num(v, -BIG, BIG));
        let zoom = field(c, "zoom", bad, |v| num(v, 0.02, 4.0));
        match (x, y, zoom) {
            (Some(x), Some(y), Some(zoom)) => {
                l.camera = Some(Camera {
                    center: Vec2::new(x, y),
                    zoom,
                })
            }
            _ => *bad = true,
        }
    }
    let Some(hosts) = field(root, "hosts", bad, |v| v.as_table()) else {
        return l;
    };
    for (name, h) in hosts {
        let Some(h) = h.as_table() else {
            *bad = true;
            continue;
        };
        let mut host = SavedHost::default();
        if let Some(a) = field(h, "order", bad, |v| v.as_array()) {
            for s in a {
                match s.as_str() {
                    Some(s) => host.order.push(s.into()),
                    None => *bad = true,
                }
            }
        }
        if let Some(tiles) = field(h, "tiles", bad, |v| v.as_table()) {
            for (tname, t) in tiles {
                let Some(t) = t.as_table() else {
                    *bad = true;
                    continue;
                };
                let x = field(t, "x", bad, |v| num(v, -BIG, BIG));
                let y = field(t, "y", bad, |v| num(v, -BIG, BIG));
                let pos = match (x, y) {
                    (Some(x), Some(y)) => Some(Vec2::new(x, y)),
                    (None, None) => None,
                    _ => {
                        *bad = true;
                        None
                    }
                };
                host.tiles.insert(
                    tname.clone(),
                    SavedTile {
                        pos,
                        scale: field(t, "scale", bad, |v| num(v, 0.01, 100.0)),
                        hidden: field(t, "hidden", bad, |v| v.as_bool()).unwrap_or(false),
                    },
                );
            }
        }
        l.hosts.insert(name.clone(), host);
    }
    l
}

fn to_table(l: &SavedLayout) -> Table {
    let f = |x: f32| Value::Float(x as f64);
    let mut root = Table::new();
    root.insert("cell_scale".into(), f(l.cell_scale));
    if let Some(c) = l.camera {
        let mut t = Table::new();
        t.insert("x".into(), f(c.center.x));
        t.insert("y".into(), f(c.center.y));
        t.insert("zoom".into(), f(c.zoom));
        root.insert("camera".into(), t.into());
    }
    let mut hosts = Table::new();
    for (name, h) in &l.hosts {
        let mut tiles = Table::new();
        for (tname, st) in &h.tiles {
            let mut t = Table::new();
            if let Some(p) = st.pos {
                t.insert("x".into(), f(p.x));
                t.insert("y".into(), f(p.y));
            }
            if let Some(s) = st.scale {
                t.insert("scale".into(), f(s));
            }
            t.insert("hidden".into(), st.hidden.into());
            tiles.insert(tname.clone(), t.into());
        }
        let mut ht = Table::new();
        let order = h.order.iter().map(|s| Value::String(s.clone()));
        ht.insert("order".into(), Value::Array(order.collect()));
        ht.insert("tiles".into(), tiles.into());
        hosts.insert(name.clone(), ht.into());
    }
    root.insert("hosts".into(), hosts.into());
    root
}

/// Creates the folder, writes `<path>.tmp`, then renames it over `path`.
pub fn save_layout(path: &Path, l: &SavedLayout) -> std::io::Result<()> {
    let text = toml::to_string(&to_table(l)).map_err(std::io::Error::other)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = beside(path, ".tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh empty folder per test (this crate has no tempfile).
    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tc-layout-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn tile(x: f32, scale: f32, hidden: bool) -> SavedTile {
        SavedTile {
            pos: Some(Vec2::new(x, -x / 2.0)),
            scale: Some(scale),
            hidden,
        }
    }

    #[test]
    fn round_trip_keeps_everything() {
        let p = dir("round").join("sub/layout.toml");
        let mut l = SavedLayout {
            camera: Some(Camera {
                center: Vec2::new(-120.5, 33.25),
                zoom: 0.75,
            }),
            cell_scale: 1.5,
            hosts: BTreeMap::new(),
        };
        l.hosts.insert(
            "localhost".into(),
            SavedHost {
                order: vec!["a.b".into(), "my \"x\"".into(), "日本".into()],
                tiles: BTreeMap::from([
                    ("a.b".into(), tile(10.0, 2.0, false)),
                    ("my \"x\"".into(), tile(-300.5, 0.5, true)),
                    ("日本".into(), SavedTile::default()),
                ]),
            },
        );
        l.hosts.insert(
            "gpu-box".into(),
            SavedHost {
                order: vec![],
                tiles: BTreeMap::from([("train".into(), tile(1.0, 1.0, true))]),
            },
        );
        save_layout(&p, &l).unwrap();
        assert!(!beside(&p, ".tmp").exists());
        assert_eq!(load_layout(&p), (Some(l), None));
    }

    #[test]
    fn missing_file_is_a_default_layout() {
        let p = dir("missing").join("layout.toml");
        assert_eq!(load_layout(&p), (Some(SavedLayout::default()), None));
        assert_eq!(SavedLayout::default().cell_scale, 1.0);
    }

    #[test]
    fn corrupt_file_is_set_aside() {
        let p = dir("corrupt").join("layout.toml");
        std::fs::write(&p, "[hosts\nzoom = ").unwrap();
        let (l, w) = load_layout(&p);
        assert_eq!(l, Some(SavedLayout::default()));
        assert!(w.is_some());
        assert!(!p.exists());
        assert_eq!(
            std::fs::read(beside(&p, ".bad")).unwrap(),
            b"[hosts\nzoom = "
        );
    }

    #[test]
    fn bad_numbers_are_dropped_alone() {
        let p = dir("badnum").join("layout.toml");
        std::fs::write(
            &p,
            "cell_scale = 3.0\n[camera]\nx = 1.0\ny = 2.0\nzoom = nan\n\
             [hosts.h]\norder = ['a', 5]\n[hosts.h.tiles.a]\nx = 4.0\ny = 5.0\nscale = -1\nhidden = true\n\
             [hosts.h.tiles.b]\nx = inf\ny = 1.0\n",
        )
        .unwrap();
        let (l, w) = load_layout(&p);
        let l = l.unwrap();
        assert!(w.is_some());
        assert_eq!((l.camera, l.cell_scale), (None, 3.0));
        let h = &l.hosts["h"];
        assert_eq!(h.order, ["a"]);
        assert_eq!(
            h.tiles["a"],
            SavedTile {
                pos: Some(Vec2::new(4.0, 5.0)),
                scale: None,
                hidden: true
            }
        );
        assert_eq!(h.tiles["b"], SavedTile::default());
    }

    #[test]
    fn wrong_shapes_are_dropped_alone() {
        let p = dir("shape").join("layout.toml");
        std::fs::write(&p, "cell_scale = 2\ncamera = 'x'\nhosts = 'y'\n").unwrap();
        let (l, w) = load_layout(&p);
        assert!(w.is_some());
        assert_eq!(
            l,
            Some(SavedLayout {
                cell_scale: 2.0,
                ..Default::default()
            })
        );
        std::fs::write(&p, "[hosts]\nh = 1\n[hosts.g]\ntiles = 'z'\n").unwrap();
        let (l, w) = load_layout(&p);
        assert!(w.is_some());
        assert_eq!(l.unwrap().hosts.len(), 1);
    }

    #[test]
    fn unreadable_file_disables_saving() {
        let p = dir("unreadable");
        let (l, w) = load_layout(&p);
        assert_eq!(l, None);
        assert!(w.is_some());
    }

    #[test]
    fn socket_gets_its_own_file() {
        assert_eq!(
            layout_path_from(Some("/s"), "/home/u", None),
            PathBuf::from("/s/tmuxcanvas/layout.toml")
        );
        assert_eq!(
            layout_path_from(None, "/home/u", None),
            PathBuf::from("/home/u/.local/state/tmuxcanvas/layout.toml")
        );
        assert_eq!(
            layout_path_from(None, "/home/u", Some("a/b")),
            PathBuf::from("/home/u/.local/state/tmuxcanvas/layout-a_b.toml")
        );
    }
}
