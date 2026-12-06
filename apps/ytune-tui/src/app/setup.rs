// The icon font setup screen, shown instead of the app when a capable terminal cannot draw the icon
// font yet: install it, copy the command, or go on in Unicode. The machine is only touched through
// effects (Effect::Setup), after a key press here.
use super::{Effect, State};
use crate::fontsetup::FontState;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use serde_json::Value;
use ytune_core::i18n::tr;

#[derive(Clone, Debug, PartialEq)]
pub enum Stage {
    /// what is missing and the choices: install, copy the command, Unicode, quit
    Intro,
    /// add the `ytune` / `yt` commands to the user PATH? (Windows, once, default yes)
    AskCmd,
    /// add the font to Windows Terminal's profiles? (default yes)
    AskWt,
    /// add it to VS Code's terminal too? (default no)
    AskVsCode,
    /// the font does not show yet: close the terminal and open it again; any key exits
    Done,
    /// cannot tell whether the font shows: ask once
    Check,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SetupOp {
    InstallFont,
    InstallCmd,
    PatchWt,
    PatchVsCode,
    /// OSC 52 clipboard
    Copy(String),
}

/// The "yes" keycap in the UI language (S, Y, J, O); "no" is N everywhere.
pub fn yes_key() -> String {
    tr("S")
}

pub const INSTALL_CMD: &str = "ytune-tui --install-icons";

#[derive(Debug)]
pub struct Setup {
    pub stage: Stage,
    pub state: FontState,
    /// result lines of what was done
    pub notes: Vec<String>,
    pub busy: bool,
    /// Windows Terminal settings / VS Code settings exist (their questions are asked)
    pub wt: bool,
    pub vscode: bool,
    /// the commands are not installed yet (Windows): offered after the font
    pub cmd: bool,
    /// only the commands question (the font needs no setup here): answering it closes the screen
    pub cmd_only: bool,
    /// the font was just installed here: a "no" at the check means restart the terminal
    pub installed_now: bool,
}

impl Setup {
    /// The screen for a startup state; None when the app starts directly.
    pub fn for_state(state: FontState, wt: bool, vscode: bool) -> Option<Setup> {
        let stage = match state {
            FontState::NotInstalled | FontState::NotInProfile => Stage::Intro,
            FontState::Unsure => Stage::Check,
            FontState::Active | FontState::Basic => return None,
        };
        Some(Setup { stage, state, notes: vec![], busy: false, wt, vscode, cmd: false, cmd_only: false, installed_now: false })
    }

    /// Just the commands question (Windows, terminals where the font needs no setup).
    pub fn cmd_only() -> Setup {
        Setup { stage: Stage::AskCmd, state: FontState::Basic, notes: vec![], busy: false, wt: false, vscode: false, cmd: true, cmd_only: true, installed_now: false }
    }

    fn after_install(&self) -> Stage {
        if self.cmd {
            Stage::AskCmd
        } else {
            self.after_cmd()
        }
    }

    fn after_cmd(&self) -> Stage {
        if self.wt {
            Stage::AskWt
        } else if self.vscode {
            Stage::AskVsCode
        } else {
            Stage::Check
        }
    }
}

impl State {
    pub fn setup_key(&mut self, k: KeyEvent) -> Vec<Effect> {
        let Some(s) = self.setup.as_mut() else { return vec![] };
        if s.busy {
            return vec![];
        }
        let c = match k.code {
            KeyCode::Char(c) => c.to_ascii_lowercase(),
            KeyCode::Enter => '\n',
            KeyCode::Esc => '\x1b',
            _ => return vec![],
        };
        let shown = yes_key().chars().next().map(|k| k.to_ascii_lowercase());
        let yes = matches!(c, 's' | 'y' | 'j' | 'o') || Some(c) == shown;
        match s.stage {
            Stage::Intro => match c {
                'i' => {
                    s.busy = true;
                    vec![Effect::Setup(SetupOp::InstallFont)]
                }
                'c' => {
                    s.notes.push(tr("Comando copiado (se o terminal permitir a área de transferência)."));
                    vec![Effect::Setup(SetupOp::Copy(INSTALL_CMD.into()))]
                }
                'u' => {
                    self.cfg.icons = "unicode".into();
                    self.setup = None;
                    vec![Effect::SaveConfig]
                }
                'q' | '\x1b' => {
                    self.quit = true;
                    vec![]
                }
                _ => vec![],
            },
            Stage::AskCmd => {
                if yes || c == '\n' {
                    s.busy = true;
                    vec![Effect::Setup(SetupOp::InstallCmd)]
                } else if c == 'n' || c == '\x1b' {
                    s.cmd = false;
                    self.cfg.cmd_asked = true;
                    if s.cmd_only {
                        self.setup = None;
                    } else {
                        s.stage = s.after_cmd();
                    }
                    vec![Effect::SaveConfig]
                } else {
                    vec![]
                }
            }
            Stage::AskWt => {
                if yes || c == '\n' {
                    s.busy = true;
                    vec![Effect::Setup(SetupOp::PatchWt)]
                } else if c == 'n' || c == '\x1b' {
                    s.stage = if s.vscode { Stage::AskVsCode } else { Stage::Check };
                    vec![]
                } else {
                    vec![]
                }
            }
            Stage::AskVsCode => {
                if yes {
                    s.busy = true;
                    vec![Effect::Setup(SetupOp::PatchVsCode)]
                } else if matches!(c, 'n' | '\n' | '\x1b') {
                    s.stage = Stage::Check;
                    vec![]
                } else {
                    vec![]
                }
            }
            // the terminal has to start again to load the font: leave (the service keeps playing)
            Stage::Done => {
                if matches!(c, '\n' | '\x1b' | 'q') {
                    self.quit = true;
                }
                vec![]
            }
            Stage::Check => {
                if yes || c == '\n' {
                    self.cfg.icons_check = format!("yes:{}", self.icons_key);
                    self.lite_auto = true;
                    self.setup = None;
                    vec![Effect::SaveConfig]
                } else if c == 'n' && s.installed_now {
                    s.stage = Stage::Done;
                    vec![]
                } else if c == 'n' {
                    self.cfg.icons_check = format!("no:{}", self.icons_key);
                    s.stage = Stage::Intro;
                    s.state = FontState::NotInProfile;
                    vec![Effect::SaveConfig]
                } else {
                    vec![]
                }
            }
        }
    }

    /// Result of a setup effect: `{op, ok, msg}`.
    pub fn on_setup_result(&mut self, p: &Value) {
        let Some(s) = self.setup.as_mut() else { return };
        s.busy = false;
        let ok = p["ok"] == true;
        if let Some(m) = p["msg"].as_str().filter(|m| !m.is_empty()) {
            s.notes.extend(m.lines().map(String::from));
        }
        match p["op"].as_str().unwrap_or("") {
            "install" if ok => {
                s.installed_now = true;
                s.stage = s.after_install();
            }
            "cmd" => {
                s.cmd = false;
                self.cfg.cmd_asked = true;
                if s.cmd_only {
                    // the result goes to a toast: the screen closes into the app
                    let note = s.notes.last().cloned().unwrap_or_default();
                    self.setup = None;
                    if !note.is_empty() {
                        self.toast(note);
                    }
                } else {
                    s.stage = s.after_cmd();
                }
            }
            "wt" => s.stage = if s.vscode { Stage::AskVsCode } else { Stage::Check },
            "vscode" => s.stage = Stage::Check,
            _ => {}
        }
    }
}
