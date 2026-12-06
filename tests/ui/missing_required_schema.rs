//! A typed subcommand loader requires the derived requirement schema.
//!
//! `Probe` implements `OrthoConfig` by hand and deliberately omits
//! `RequiredConfigSchema`, so the blanket `SubcmdConfigMerge` implementation
//! must not apply.

use clap::Parser;
use ortho_config::{OrthoConfig, OrthoResult, SubcmdConfigMerge};
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Parser, Serialize, Deserialize)]
#[command(name = "probe")]
struct Probe {
    #[arg(long)]
    value: Option<String>,
}

impl OrthoConfig for Probe {
    fn load_from_iter<I, T>(iter: I) -> OrthoResult<Self>
    where
        I: IntoIterator<Item = T>,
        T: Into<std::ffi::OsString> + Clone,
    {
        let _ = iter;
        Ok(Self::default())
    }
}

fn main() {
    let probe = Probe::default();
    let _ = probe.load_and_merge();
}