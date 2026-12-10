//! Progress of a running or finished update, written to
//! `<work>/status.json` so the Updates screen (served by the old or the new
//! server) can follow it, and the outcome of the last run for the admin
//! notice.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Running,
    Done,
    Failed,
    RolledBack,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub state: State,
    /// Version running before.
    pub from: String,
    /// Version being installed (or restored, for a rollback).
    pub to: String,
    /// One line per step, as WordPress's update screen prints them.
    pub log: Vec<String>,
    /// The error, for Failed and RolledBack.
    #[serde(default)]
    pub error: Option<String>,
    /// `automatic`, `admin` or `cli`.
    #[serde(default)]
    pub trigger: String,
    pub updated_at: i64,
    /// The admin has seen the outcome notice.
    #[serde(default)]
    pub dismissed: bool,
}

/// Writes [`Status`] atomically as an update proceeds.
pub struct StatusFile {
    path: PathBuf,
    pub status: Status,
    /// Echo each step to stderr (the CLI).
    pub echo: bool,
}

impl StatusFile {
    pub fn new(work: &Path, from: &str, to: &str, trigger: &str) -> Self {
        Self {
            path: path(work),
            status: Status {
                state: State::Running,
                from: from.into(),
                to: to.into(),
                log: Vec::new(),
                error: None,
                trigger: trigger.into(),
                updated_at: crate::now(),
                dismissed: false,
            },
            echo: false,
        }
    }

    pub fn step(&mut self, line: impl Into<String>) {
        let line = line.into();
        if self.echo {
            eprintln!("{line}");
        }
        self.status.log.push(line);
        self.save();
    }

    pub fn set_target(&mut self, to: &str) {
        self.status.to = to.into();
        self.save();
    }

    pub fn finish(&mut self, state: State, error: Option<String>) {
        if self.echo
            && let Some(e) = &error
        {
            eprintln!("Error: {e}");
        }
        self.status.state = state;
        self.status.error = error;
        self.save();
    }

    fn save(&mut self) {
        self.status.updated_at = crate::now();
        let _ = write(&self.path, &self.status);
    }
}

pub fn path(work: &Path) -> PathBuf {
    work.join("status.json")
}

pub fn read(work: &Path) -> Option<Status> {
    serde_json::from_slice(&fs::read(path(work)).ok()?).ok()
}

pub fn write(path: &Path, status: &Status) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension(format!("json.{}", std::process::id()));
    fs::write(
        &tmp,
        serde_json::to_vec_pretty(status).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// Mark the outcome notice as seen.
pub fn dismiss(work: &Path) {
    if let Some(mut status) = read(work) {
        status.dismissed = true;
        let _ = write(&path(work), &status);
    }
}
