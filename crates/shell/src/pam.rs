use std::path::{Path, PathBuf};

use glass_bench::core::text_field::TextField;
use zeroize::Zeroizing;

pub type Secret = Zeroizing<String>;

const PAM_MAX_RESP_SIZE: usize = 512;
const DIRS: [&str; 2] = ["/etc/pam.d", "/usr/lib/pam.d"];

pub fn secret_field() -> TextField {
    plain_field().secret()
}

pub fn plain_field() -> TextField {
    TextField::new(PAM_MAX_RESP_SIZE - 1)
}

#[derive(Debug, PartialEq)]
pub struct Stack {
    pub path: PathBuf,
    pub auth: Vec<String>,
}

impl Stack {
    pub fn fingerprint(&self) -> bool {
        self.auth.iter().any(|line| line.contains("pam_fprintd"))
    }
}

pub fn stack(service: &str) -> Option<Stack> {
    stack_in(&DIRS.map(Path::new), service)
}

pub fn stack_in(dirs: &[&Path], service: &str) -> Option<Stack> {
    let (path, text) = read(dirs, service)?;
    let mut auth = Vec::new();
    follow(dirs, &text, &mut vec![service.to_string()], &mut auth);
    Some(Stack { path, auth })
}

fn read(dirs: &[&Path], service: &str) -> Option<(PathBuf, String)> {
    dirs.iter().find_map(|dir| {
        let path = dir.join(service);
        let text = std::fs::read_to_string(&path).ok()?;
        Some((path, text))
    })
}

fn follow(dirs: &[&Path], text: &str, seen: &mut Vec<String>, auth: &mut Vec<String>) {
    for line in text.lines().map(str::trim) {
        let mut words = line.split_whitespace();
        let included = match (words.next(), words.next(), words.next()) {
            (Some("@include"), Some(name), _) if name == "common-auth" => Some(name),
            (Some("auth"), Some("include" | "substack"), Some(name)) => Some(name),
            (Some("auth" | "-auth"), _, _) => None,
            _ => continue,
        };
        auth.push(line.to_string());
        if let Some(name) = included
            && !seen.iter().any(|s| s == name)
        {
            seen.push(name.to_string());
            if let Some((_, inner)) = read(dirs, name) {
                follow(dirs, &inner, seen, auth);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_lines_are_followed_through_includes() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
        write(
            "locker",
            "# x\nauth include login\naccount required pam_a.so\n",
        );
        write(
            "login",
            "@include common-auth\nauth optional pam_group.so\n",
        );
        write(
            "common-auth",
            "auth sufficient pam_fprintd.so\nauth include locker\n",
        );
        let stack = stack_in(&[dir.path()], "locker").unwrap();
        assert_eq!(
            stack.auth,
            [
                "auth include login",
                "@include common-auth",
                "auth sufficient pam_fprintd.so",
                "auth include locker",
                "auth optional pam_group.so",
            ]
        );
        assert!(stack.fingerprint());
        assert_eq!(stack_in(&[dir.path()], "absent"), None);
    }
}
