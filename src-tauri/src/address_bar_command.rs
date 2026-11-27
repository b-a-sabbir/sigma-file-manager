// SPDX-License-Identifier: GPL-3.0-or-later
// License: GNU GPLv3 or later. See the license file in the project root for more information.
// Copyright © 2021 - present Aleksey Hoffman. All rights reserved.

#![cfg_attr(not(windows), allow(dead_code, unused_imports))]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

// Characters that cmd.exe would interpret as operators.
// Commands containing them are rejected so that only a single program is launched.
fn has_unsupported_characters(command: &str) -> bool {
    command
        .chars()
        .any(|character| matches!(character, '&' | '|' | '<' | '>' | '^' | '%'))
}

// Returns the first token of the command line, supporting a quoted program path.
fn split_program(command: &str) -> Option<String> {
    let trimmed = command.trim();

    if let Some(rest) = trimmed.strip_prefix('"') {
        let end = rest.find('"')?;
        return Some(rest[..end].to_string());
    }

    trimmed
        .split_whitespace()
        .next()
        .map(|token| token.to_string())
}

fn executable_extensions() -> Vec<String> {
    let raw = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string());

    raw.split(';')
        .filter(|extension| !extension.is_empty())
        .map(|extension| extension.to_string())
        .collect()
}

fn find_in_directory(directory: &Path, program: &str, extensions: &[String]) -> Option<PathBuf> {
    if Path::new(program).extension().is_some() {
        let candidate = directory.join(program);

        if candidate.is_file() {
            return Some(candidate);
        }
    }

    for extension in extensions {
        let candidate = directory.join(format!("{program}{extension}"));

        if candidate.is_file() {
            return Some(candidate);
        }
    }

    None
}

// Mirrors how Windows resolves a command: explicit path, then the working
// directory, then every directory listed in PATH. Returns the resolved file.
fn find_program(program: &str, working_directory: &Path) -> Option<PathBuf> {
    let extensions = executable_extensions();
    let has_directory_part =
        program.contains('\\') || program.contains('/') || program.contains(':');

    if has_directory_part {
        let path = if Path::new(program).is_absolute() {
            PathBuf::from(program)
        } else {
            working_directory.join(program)
        };

        let parent = path.parent()?;
        let name = path.file_name().and_then(|name| name.to_str())?;

        return find_in_directory(parent, name, &extensions);
    }

    if let Some(found) = find_in_directory(working_directory, program, &extensions) {
        return Some(found);
    }

    let path_variable = std::env::var_os("PATH")?;

    std::env::split_paths(&path_variable)
        .find_map(|directory| find_in_directory(&directory, program, &extensions))
}

fn is_batch_script(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| {
            extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat")
        })
        .unwrap_or(false)
}

#[cfg(windows)]
fn launch(command: &str, working_directory: &str) -> Result<bool, String> {
    let command = command.trim();

    if command.is_empty() || has_unsupported_characters(command) {
        return Ok(false);
    }

    let directory = PathBuf::from(working_directory.replace('/', "\\"));

    if !directory.is_dir() {
        return Ok(false);
    }

    let Some(program) = split_program(command) else {
        return Ok(false);
    };

    let Some(program_path) = find_program(&program, &directory) else {
        return Ok(false);
    };

    let mut process = Command::new("cmd");

    if is_batch_script(&program_path) {
        // Scripts such as "code.cmd" run hidden, otherwise a console window stays open.
        process
            .raw_arg(format!("/C \"{}\"", command))
            .current_dir(&directory)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW);
    } else {
        // "start" opens console programs (cmd, powershell) in a new window and
        // GUI programs (notepad) normally, like the Explorer address bar.
        process
            .raw_arg(format!(
                "/C start \"\" /D \"{}\" {}",
                directory.display(),
                command
            ))
            .creation_flags(CREATE_NO_WINDOW);
    }

    process.spawn().map_err(|error| error.to_string())?;

    Ok(true)
}

#[cfg(not(windows))]
fn launch(command: &str, working_directory: &str) -> Result<bool, String> {
    let _ = (command, working_directory);
    Ok(false)
}

/// Returns Ok(true) when the command was found and launched,
/// Ok(false) when the text is not a runnable command.
#[tauri::command]
pub fn run_address_bar_command(
    command: String,
    working_directory: String,
) -> Result<bool, String> {
    launch(&command, &working_directory)
}