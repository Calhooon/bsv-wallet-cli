//! The process environment as a program starts with it: the `.env` file's
//! variables put in it, all of them or none.

use crate::env_file::{EnvFile, EnvFileRefused};

/// The `.env` file's variables into the process environment, before it is
/// read: the working directory's file, else the nearest above it; none is
/// no fault. The file is read whole before any variable of it is set, and a
/// variable the environment already holds keeps its value.
///
/// # Errors
///
/// The file exists and cannot be read whole: nothing of it is set.
pub fn load_env_file() -> Result<(), EnvFileRefused> {
    // With no working directory there is none to look in.
    let Ok(dir) = std::env::current_dir() else {
        return Ok(());
    };
    if let Some(file) = EnvFile::nearest(&dir)? {
        for (name, value) in file.variables() {
            if std::env::var_os(&name).is_none() {
                std::env::set_var(name, value);
            }
        }
    }
    Ok(())
}
