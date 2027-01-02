use std::fmt;

/// A Windows executable identifier could not be normalized.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExecutablePathError {
    /// The path is malformed, relative, or does not end in `.exe`.
    InvalidPath,
    /// The filesystem resolved the path to a name that is not Unicode.
    NonUnicode,
}

impl fmt::Display for ExecutablePathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath => f.write_str("Expected an absolute Windows executable path (.exe)"),
            Self::NonUnicode => f.write_str("The executable path is not valid Unicode"),
        }
    }
}

impl std::error::Error for ExecutablePathError {}

/// Normalizes an absolute drive or UNC path to a Windows `.exe` identifier.
///
/// On Windows this can access the filesystem to resolve existing links and
/// short names. When that lookup fails, the lexical result is returned so a
/// missing executable can still be identified by its full path. Other platforms
/// return the lexical result. The returned path preserves the resolved spelling.
pub fn normalize_executable_path(path: &str) -> Result<String, ExecutablePathError> {
    let lexical = lexical_executable_path(path)?;
    #[cfg(windows)]
    if let Ok(canonical) = std::fs::canonicalize(&lexical) {
        let canonical = canonical.to_str().ok_or(ExecutablePathError::NonUnicode)?;
        return lexical_executable_path(canonical);
    }
    Ok(lexical)
}

/// Compares two executable paths encoded as UTF-16, without filesystem access.
///
/// Windows uses its case-insensitive ordinal comparison. Other platforms
/// compare the code units exactly. Normalize paths before encoding when the
/// identifiers may have different separators, prefixes, or filesystem aliases.
pub fn same_executable_path_key(left: &[u16], right: &[u16]) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Globalization::{CSTR_EQUAL, CompareStringOrdinal};
        let (Ok(left_len), Ok(right_len)) = (i32::try_from(left.len()), i32::try_from(right.len()))
        else {
            return false;
        };
        // SAFETY: Both slices have the initialized code units specified by the lengths.
        unsafe {
            CompareStringOrdinal(left.as_ptr(), left_len, right.as_ptr(), right_len, 1)
                == CSTR_EQUAL
        }
    }
    #[cfg(not(windows))]
    {
        left == right
    }
}

fn lexical_executable_path(path: &str) -> Result<String, ExecutablePathError> {
    let invalid = ExecutablePathError::InvalidPath;
    if path.chars().any(char::is_control) {
        return Err(invalid);
    }
    let separated = path.trim().replace('/', "\\");
    let unprefixed = if separated
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(r"\\?\UNC\"))
    {
        format!(r"\\{}", &separated[8..])
    } else if let Some(path) = separated.strip_prefix(r"\\?\") {
        path.to_owned()
    } else {
        separated
    };
    let bytes = unprefixed.as_bytes();
    let (root, rest) = if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && bytes[2] == b'\\'
    {
        (unprefixed[..3].to_owned(), &unprefixed[3..])
    } else if let Some(network) = unprefixed.strip_prefix(r"\\") {
        let mut parts = network.splitn(3, '\\');
        let server = parts
            .next()
            .filter(|value| !value.is_empty())
            .ok_or(invalid)?;
        let share = parts
            .next()
            .filter(|value| !value.is_empty())
            .ok_or(invalid)?;
        if [server, share]
            .iter()
            .any(|value| *value == "." || *value == "..")
        {
            return Err(invalid);
        }
        (
            format!(r"\\{server}\{share}\"),
            parts.next().ok_or(invalid)?,
        )
    } else {
        return Err(invalid);
    };
    let mut components = Vec::new();
    for component in rest.split('\\') {
        match component {
            "" | "." => {}
            ".." => {
                components.pop();
            }
            value
                if value.ends_with([' ', '.'])
                    || value.contains(['<', '>', ':', '"', '|', '?', '*']) =>
            {
                return Err(invalid);
            }
            value => components.push(value),
        }
    }
    let result = format!("{root}{}", components.join("\\"));
    if components.is_empty() || !result.to_ascii_lowercase().ends_with(".exe") {
        return Err(invalid);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_drive_unc_and_verbatim_executable_paths() {
        for (input, expected) in [
            (r" C:/Owned/Unused/.././Editor.EXE ", r"C:\Owned\Editor.EXE"),
            (r"\\?\C:\Owned\Editor.exe", r"C:\Owned\Editor.exe"),
            (r"\\server\share\Editor.exe", r"\\server\share\Editor.exe"),
            (
                r"\\?\unc\server\share\Unused\..\Editor.exe",
                r"\\server\share\Editor.exe",
            ),
            (r"C:\..\Owned\Editor.exe", r"C:\Owned\Editor.exe"),
        ] {
            assert_eq!(lexical_executable_path(input).unwrap(), expected);
        }
    }

    #[test]
    fn rejects_invalid_executable_paths() {
        for path in [
            r"C:Editor.exe",
            r"\Owned\Editor.exe",
            r"\\.\C:\Editor.exe",
            r"\\server\share.exe",
            r"C:\Owned.\Editor.exe",
            r"C:\Owned\Editor.txt",
            r"C:\Owned\Editor.exe:stream",
            "Editor.exe",
            "C:/Owned/Editor\0.exe",
        ] {
            assert_eq!(
                normalize_executable_path(path),
                Err(ExecutablePathError::InvalidPath),
                "{path}"
            );
        }
    }

    #[test]
    fn missing_executable_uses_lexical_path() {
        // A child of this test executable cannot exist.
        #[cfg(windows)]
        let executable = std::env::current_exe().unwrap();
        #[cfg(windows)]
        let directory = executable.to_str().unwrap();
        #[cfg(not(windows))]
        let directory = r"Z:\Owned";
        let input = format!(r"{directory}\Unused\..\Missing.exe");
        let expected = format!(r"{directory}\Missing.exe");
        assert_eq!(
            normalize_executable_path(&input).unwrap(),
            lexical_executable_path(&expected).unwrap()
        );
    }

    #[cfg(windows)]
    #[test]
    fn resolves_the_file_spelling_of_an_existing_case_alias() {
        let executable = std::env::current_exe().unwrap();
        let canonical = executable.canonicalize().unwrap();
        let canonical_name = canonical.file_name().unwrap().to_str().unwrap();
        let mut alias_name = canonical_name.to_ascii_uppercase();
        if alias_name == canonical_name {
            alias_name.make_ascii_lowercase();
        }
        let alias = canonical.with_file_name(alias_name);
        let alias = alias.to_str().unwrap();
        let expected = if std::path::Path::new(alias).exists() {
            canonical.to_str().unwrap()
        } else {
            alias
        };
        assert_eq!(
            normalize_executable_path(alias).unwrap(),
            lexical_executable_path(expected).unwrap()
        );
    }

    #[test]
    fn compares_encoded_paths_with_platform_case_mapping() {
        let key: Vec<u16> = r"C:\Owned\Äpp\Editor.exe".encode_utf16().collect();
        let alias: Vec<u16> = r"c:\owned\äpp\EDITOR.EXE".encode_utf16().collect();
        let different: Vec<u16> = r"C:\Owned\Äpp\Other.exe".encode_utf16().collect();
        let decomposed: Vec<u16> = "C:\\Owned\\A\u{308}pp\\Editor.exe".encode_utf16().collect();
        assert!(same_executable_path_key(&key, &key));
        assert_eq!(same_executable_path_key(&key, &alias), cfg!(windows));
        assert!(!same_executable_path_key(&key, &different));
        assert!(!same_executable_path_key(&key, &decomposed));
    }
}
