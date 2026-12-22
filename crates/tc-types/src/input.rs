#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub logo: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
}

impl Mods {
    /// Every flag set in `o` is set in `self`.
    pub fn contains(self, o: Mods) -> bool {
        (self.ctrl || !o.ctrl)
            && (self.alt || !o.alt)
            && (self.shift || !o.shift)
            && (self.logo || !o.logo)
    }
}
