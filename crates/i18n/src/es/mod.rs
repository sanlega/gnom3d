//! Spanish catalogue: `(English, Spanish)` pairs, one file per area of the code. Each file is owned
//! by the code it translates; keep entries in the order the text appears there.

mod artnet;
mod cli;
mod core;
mod desktop;
mod library;
mod render_window;
mod reports;

pub(crate) static CATALOGUES: &[&[(&str, &str)]] =
    &[desktop::ES, render_window::ES, library::ES, reports::ES, core::ES, artnet::ES, cli::ES];
