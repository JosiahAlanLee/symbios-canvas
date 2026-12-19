//! `canvas`: the command line with which AI agents show their human partner things on a symbios-canvas, as a
//! library, so that tests and its MCP server ([`mcp`]) can run its commands as the binary does.
//!
//! Every command prints ONE JSON object on stdout, an [`Output`]; anything meant for a person goes to stderr. The
//! exit code is 0 when the command worked and 1 when it did not. [`run`] runs one command line in the surroundings
//! an [`Env`] gives: the binary hands it its process's, a test its own. The two commands that print more, `watch` and
//! the helper `guitar quiz`, print one JSON object a line as each comes, and the last line is the [`Output`];
//! [`run_to`] hands those lines to a writer of the caller's.
//!
//! - [`client`] sends one call to the running canvas and reads its answer, or follows a watch.
//! - [`launch`] starts, stops and restarts the canvas.
//! - [`mcp`] serves the commands over MCP, `canvas mcp`, for a harness that gives its agent no shell.
//!
//! A name no command has is looked for in the kit's directory: `canvas <name>` runs the executable `canvas-<name>`
//! there, a script of the person's, and holds it to what holds for a command: one JSON object and the exit code
//! (canvas #80).

pub mod client;
mod commands;
mod content;
mod document;
mod env;
mod export;
mod kit;
mod known;
pub mod launch;
pub mod mcp;
mod pdf;
mod scripts;
mod words;

pub use commands::{Output, run, run_os, run_os_to, run_to};
pub use env::Env;
