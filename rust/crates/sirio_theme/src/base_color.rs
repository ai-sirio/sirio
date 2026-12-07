//! The base colours the picker offers.
//!
//! Five are quoted from Tailwind's neutral families at their 500 step, the same
//! list shadcn offers as its base colour and the list bezel's `BASE_COLORS` held.
//! They are hues, not palettes: a hue rotates every grey of the palette and
//! leaves lightness alone.
//!
//! Sirio adds four presets. `Notte` is a hue *and* a ladder: four given dark
//! surfaces that are lighter than the other bases' dark page. `Onice` is a ladder
//! alone, with no hue: the same kind of solid grey ladder `Neutral` paints,
//! started at pure black. `Argilla` and `Grafite` are the two palettes of
//! Claude's desktop app, read from claude.ai: the warm `[data-theme=claude]`
//! one and the newer, nearly neutral `cds` one. Each is a hue, a ladder in both
//! appearances and a text ladder, because Claude's text is part of the look.
//!
//! What each base paints is frozen in `presets.rs`, the only colour source: no
//! ladder or hue in this file derives a token, and nothing builds a bezel theme
//! from a base. Where the frozen values came from is in
//! `docs/THEME-PROVENANCE.md`, "Where the values come from".

/// One of five Tailwind base colours, or one of Sirio's own presets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BaseColor {
    /// The shipped grey, carrying no hue at all. Both appearances paint the
    /// approved surface ladder frozen in `presets.rs`.
    #[default]
    Neutral,
    Stone,
    Zinc,
    Gray,
    Slate,
    /// Sirio's preset: a cool hue on every grey, and in dark four given
    /// surfaces. Light has no ladder of its own and is the hue alone.
    Notte,
    /// Sirio's darkest preset: no hue, and in dark a grey ladder that starts
    /// at pure black. Black has no light form, so light is Neutral's own
    /// ladder.
    Onice,
    /// Claude's desktop app in its warm palette (`[data-theme=claude]` on
    /// claude.ai): brown-grey surfaces, ivory text. Both appearances.
    Argilla,
    /// Claude's desktop app in its newer `cds` palette (`colorVersion` v2):
    /// near-neutral greys with a warm trace, darker than Argilla.
    Grafite,
}

impl BaseColor {
    /// Every variant, in the order the picker offers them — bezel's own
    /// order in `BASE_COLORS`, neutral first, Sirio's presets last.
    pub const ALL: [Self; 9] = [
        Self::Neutral,
        Self::Stone,
        Self::Zinc,
        Self::Gray,
        Self::Slate,
        Self::Notte,
        Self::Onice,
        Self::Argilla,
        Self::Grafite,
    ];

    /// The user-visible name. Tailwind's for the five, because a user
    /// who has met these names anywhere else has met exactly these colours;
    /// Sirio's own for the presets.
    pub fn title(self) -> &'static str {
        match self {
            Self::Neutral => "Neutral",
            Self::Stone => "Stone",
            Self::Zinc => "Zinc",
            Self::Gray => "Gray",
            Self::Slate => "Slate",
            Self::Notte => "Notte",
            Self::Onice => "Onice",
            Self::Argilla => "Argilla",
            Self::Grafite => "Grafite",
        }
    }
}
