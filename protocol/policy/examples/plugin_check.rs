//! The authoring check uses exactly the reader and colors shipped in Nightjar.
use nightjar_policy::plugin::{self, Form, Options};
use std::io::Read;

fn main() -> Result<(), String> {
    let mut bytes = Vec::new();
    std::io::stdin()
        .take(plugin::MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    let plugin =
        plugin::read(&bytes).map_err(|reason| format!("Cannot use this plugin ({reason:?})"))?;
    let mut corrected = false;
    for form in [Form::Phone, Form::Tablet, Form::Desktop, Form::Tv] {
        for palette in &plugin.palettes {
            for day in [false, true] {
                if day && palette.day.is_none() {
                    continue;
                }
                let options = Options {
                    form,
                    day,
                    ..Default::default()
                };
                let look = plugin
                    .resolve(&palette.id, &options)
                    .map_err(|reason| format!("{reason:?}"))?;
                for change in look.corrections {
                    corrected = true;
                    eprintln!(
                        "{} {} {form:?} {} #{:06X} → #{:06X}",
                        palette.id,
                        if day { "day" } else { "night" },
                        change.field,
                        change.from.0,
                        change.to.0
                    );
                }
            }
        }
    }
    if corrected {
        Err("Choose colors that need no contrast corrections.".into())
    } else {
        Ok(())
    }
}
