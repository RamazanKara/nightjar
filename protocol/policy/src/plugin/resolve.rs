//! Resolve only when the launcher changes its choice or environment.

use super::*;

pub fn resolve(choice: &Choice, options: &Options) -> Result<Option<Look>, Reason> {
    if choice.id.is_empty() {
        return Ok(None);
    }
    bundled(&choice.id)?
        .resolve(&choice.palette, options)
        .map(Some)
}

impl Plugin {
    fn selected(&self, palette: &str) -> Result<&Palette, Reason> {
        if self.needs > PARTS {
            return Err(Reason::Needs);
        }
        self.palettes
            .iter()
            .find(|p| p.id == palette)
            .or_else(|| self.palettes.first())
            .ok_or(Reason::Invalid)
    }

    pub(super) fn selection(&self, palette: &str) -> Result<Choice, Reason> {
        Ok(Choice {
            id: self.id.clone(),
            palette: self.selected(palette)?.id.clone(),
            name: self.name.clone(),
        })
    }

    pub fn resolve(&self, palette: &str, options: &Options) -> Result<Look, Reason> {
        let choice = self.selection(palette)?;
        let p = self.selected(&choice.palette)?;
        let day = options.day && !options.oled && p.day.is_some();
        let mut swatch = p.day.filter(|_| day).unwrap_or(p.night);
        if options.oled {
            swatch.canvas = Rgb(0);
        }
        let mut parts = self.parts(options.form).clone();
        if options.form != Form::Tv {
            parts.home.bar = Bar::Visible;
            parts.game.bar = Bar::Visible;
        }
        if options.oled || options.high_contrast {
            parts.background = Backdrop::default();
        }
        if !options.language.is_empty() && !crate::input_glyphs::figtree_covers(&options.language) {
            parts.faces = Faces {
                titles: Face::System,
                text: Face::System,
            };
        }
        if let Some(library) = options.library {
            parts.home.library = library;
        }
        if options.reduced_motion {
            parts.motion = Motion::None;
            parts.focus.grow = 1.0;
        }
        let (spacing, row_height) = match parts.space {
            Space::Regular => (1.0, 56),
            Space::Compact => (0.7, 50),
            Space::Roomy => (1.18, 64),
        };
        let mut corrections = Vec::new();
        let colors = if options.high_contrast {
            None
        } else {
            Some(colors::derive(
                swatch,
                day,
                parts.focus.ring,
                &mut parts.background,
                &mut corrections,
            ))
        };
        Ok(Look {
            choice,
            day,
            always_dark: p.day.is_none(),
            colors,
            parts,
            spacing,
            control_min: 48,
            bar_min: if options.form == Form::Tv { 40 } else { 48 },
            row_height,
            muted: options.muted,
            corrections,
        })
    }
}
