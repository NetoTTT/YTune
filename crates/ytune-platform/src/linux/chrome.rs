// Linux: the main window keeps the window manager's own frame for now, so there is no title bar to
// remove and no move loop to start. Same API as the Windows module; no `Handle` is produced on Linux.
#[derive(Clone, Copy)]
pub struct Handle(());

pub fn set_drag_area(_f: impl Fn() -> (i32, i32, i32) + 'static) {}

pub fn install(_h: Handle) {}

pub fn drag(_h: Handle) {}

pub fn activate(_h: Handle) {}
