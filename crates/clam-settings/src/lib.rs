//! What every settings applet shares: the shell-dialog wrapper, the applet
//! loop, the `clam-configd` command line and the applet-side sound lookup. The
//! applets themselves decide what to ask and what to do with the answers.

pub mod compiled;
pub mod configd;
pub mod dialogs;
pub mod sound;
pub mod theme;
