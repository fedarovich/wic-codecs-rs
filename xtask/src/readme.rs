//! `cargo xtask readme`: the parts of the README that say what the format table says.
//!
//! The README holds generated sections between a pair of comments, `<!-- generated:<name> -->` and
//! `<!-- /generated:<name> -->`: the table of formats, the pixel formats, the options of the encoders and the
//! identifiers. The task writes them anew from `wic_codecs_core::formats`; with `--check` it changes nothing and
//! fails when the README is not what it would write, which is how the CI keeps the two together.

use std::fmt::Write as _;
use std::fs;

use clap::Args;
use wic_codecs_core::formats::{self, Format};
use wic_codecs_core::{OptionDefault, PixelFormat};

use crate::util::{TaskResult, repo_root};

/// Arguments of `cargo xtask readme`.
#[derive(Args)]
pub(crate) struct ReadmeArgs {
    /// Changes nothing, and fails when the README is not up to date.
    #[arg(long)]
    pub(crate) check: bool,
}

/// A generated section: its name and what makes its text.
type Section = (&'static str, fn() -> String);

/// The generated sections.
const SECTIONS: [Section; 4] = [
    ("formats", formats_table),
    ("pixel-formats", pixel_formats_table),
    ("options", options_tables),
    ("identifiers", identifiers_table),
];

/// Runs `cargo xtask readme`.
pub(crate) fn run(args: &ReadmeArgs) -> TaskResult {
    let path = repo_root().join("README.md");
    let current = fs::read_to_string(&path)?.replace("\r\n", "\n");
    let mut updated = current.clone();
    for (name, make) in SECTIONS {
        updated = replace_section(&updated, name, &make())?;
    }
    if updated == current {
        eprintln!("README.md is up to date.");
    } else if args.check {
        return Err("README.md does not match the format table: run cargo xtask readme".into());
    } else {
        fs::write(&path, updated)?;
        eprintln!("Updated README.md.");
    }
    Ok(())
}

/// Replaces what lies between the two comments of a section with new text.
fn replace_section(text: &str, name: &str, content: &str) -> TaskResult<String> {
    let begin = format!("<!-- generated:{name} -->");
    let end = format!("<!-- /generated:{name} -->");
    let start = text.find(&begin).ok_or_else(|| format!("README.md has no {begin}"))? + begin.len();
    let stop = text[start..].find(&end).ok_or_else(|| format!("README.md has no {end}"))? + start;
    Ok(format!("{}\n{}\n{}", &text[..start], content.trim_end(), &text[stop..]))
}

fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

/// Escapes what would end a cell of a Markdown table.
fn cell(text: &str) -> String {
    text.replace('|', "\\|")
}

fn code_list(items: &[&str]) -> String {
    items.iter().map(|item| format!("`{item}`")).collect::<Vec<_>>().join(" ")
}

fn formats_table() -> String {
    let mut text = String::from(
        "| Format | Key | File extensions | Built on | Animation | Lossless | Registered by default |\n\
         |---|---|---|---|---|---|---|\n",
    );
    for format in formats::all() {
        let name = if format.requires_heic {
            format!("{} ¹", format.display_name)
        } else {
            format.display_name.into()
        };
        let _ = writeln!(
            text,
            "| {name} | `{}` | {} | {} | {} | {} | {} |",
            format.key,
            code_list(format.extensions),
            cell(format.libraries),
            yes_no(format.animation),
            yes_no(format.lossless),
            if format.inbox { "no: Windows has a codec" } else { "yes" },
        );
    }
    text.push_str("\n¹ Not in the flavor without HEIC.\n");
    text
}

fn pixel_format_names(formats: &[PixelFormat]) -> String {
    formats.iter().map(|format| format!("`{}`", format.wic_name())).collect::<Vec<_>>().join(", ")
}

fn pixel_formats_table() -> String {
    let mut text = String::from("| Format | The decoder hands out | The encoder takes |\n|---|---|---|\n");
    for format in formats::all() {
        let _ = writeln!(
            text,
            "| {} | {} | {} |",
            format.display_name,
            pixel_format_names(format.decoder_formats),
            pixel_format_names(format.encoder_formats)
        );
    }
    text
}

fn default_text(default: OptionDefault) -> String {
    match default {
        OptionDefault::Bool(value) => format!("`{value}`"),
        OptionDefault::U8(value) => format!("`{value}`"),
        OptionDefault::I32(value) => format!("`{value}`"),
        OptionDefault::U32(value) => format!("`{value}`"),
        OptionDefault::F32(value) => format!("`{value}`"),
        OptionDefault::Str("") => "empty".to_owned(),
        OptionDefault::Str(value) => format!("`{value}`"),
    }
}

fn options_tables() -> String {
    let mut text = String::new();
    for format in formats::all() {
        let _ = write!(
            text,
            "#### {}\n\n| Option | Type | Default | Meaning |\n|---|---|---|---|\n",
            format.display_name
        );
        for option in format.options {
            let _ = writeln!(
                text,
                "| `{}` | `{}` | {} | {} |",
                option.name,
                option.default.option_type().vartype_name(),
                default_text(option.default),
                cell(option.doc)
            );
        }
        text.push('\n');
    }
    text
}

fn container_note(format: &Format) -> &'static str {
    if format.wic_container.is_some() { " (of WIC)" } else { "" }
}

fn identifiers_table() -> String {
    let mut text = String::from("| What | GUID |\n|---|---|\n");
    let _ = writeln!(text, "| Vendor (`Vendor` of every codec) | `{}` |", formats::VENDOR);
    let _ = writeln!(text, "| Upgrade code of the installers | `{}` |", formats::UPGRADE_CODE);
    let _ = writeln!(text, "| ETW provider `WicCodecsRs` | `{}` |", formats::ETW_PROVIDER);
    text.push_str("\n| Format | Decoder CLSID | Encoder CLSID | Container format |\n|---|---|---|---|\n");
    for format in formats::all() {
        let _ = writeln!(
            text,
            "| {} | `{}` | `{}` | `{}`{} |",
            format.display_name,
            format.decoder_clsid(),
            format.encoder_clsid(),
            format.container_format(),
            container_note(format)
        );
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_section_is_replaced_between_its_comments() {
        let text = "a\n<!-- generated:x -->\nold\n<!-- /generated:x -->\nb\n";
        let replaced = replace_section(text, "x", "new\n").expect("the section is there");
        assert_eq!(replaced, "a\n<!-- generated:x -->\nnew\n<!-- /generated:x -->\nb\n");
        // Writing the same again changes nothing
        assert_eq!(replace_section(&replaced, "x", "new").expect("the section is there"), replaced);
        assert!(replace_section(text, "y", "new").is_err());
    }

    #[test]
    fn every_format_is_in_every_table() {
        for (name, make) in SECTIONS {
            let text = make();
            for format in formats::all() {
                assert!(text.contains(format.display_name), "{name} has no {}", format.display_name);
            }
        }
        let identifiers = identifiers_table();
        for format in formats::all() {
            assert!(identifiers.contains(&format.decoder_clsid().to_string()));
            assert!(identifiers.contains(&format.encoder_clsid().to_string()));
        }
    }

    #[test]
    fn the_bars_of_a_description_do_not_end_its_cell() {
        assert_eq!(cell("a | b"), "a \\| b");
    }
}
