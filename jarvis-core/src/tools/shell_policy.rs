//! How risky a shell command is, decided by parsing it, not by matching text.
//!
//! ```text
//! read     only looks at things → may run without asking
//! write    changes something, or cannot be proven harmless → asks
//! danger   destructive or privileged → asks with a warning
//! blocked  never runs, in any permission mode
//! ```
//!
//! The rule is "prove it is a read": anything unknown, dynamic or unparsable is at least a
//! write, so a gap in this parser costs one extra question and nothing more. The tokenizer
//! below understands quotes, `$VAR`/`${…}`, `$(…)`, backticks, `<(…)`, redirections,
//! here-documents, comments and the list/pipe operators; anything else is a write.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

use super::paths::{expand, is_sensitive_path, resolve_path};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Read,
    Write,
    Danger,
    Blocked,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Read => "read",
            Level::Write => "write",
            Level::Danger => "danger",
            Level::Blocked => "blocked",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    pub level: Level,
    pub reason: String,
}

impl Verdict {
    fn new(level: Level, reason: impl Into<String>) -> Self {
        Self { level, reason: reason.into() }
    }
    fn read() -> Self {
        Self::new(Level::Read, "")
    }
    fn worse(self, other: Verdict) -> Verdict {
        if other.level > self.level {
            other
        } else {
            self
        }
    }
}

fn set(words: &str) -> Vec<&str> {
    words.split_whitespace().collect()
}

static INFO: LazyLock<Vec<&str>> = LazyLock::new(|| {
    set("ls pwd stat file du df free uptime whoami id uname which type ps nproc arch lscpu lsblk \
         lsusb lspci groups tty true false echo printf basename dirname realpath readlink cal \
         sha256sum md5sum")
});
static CONTENT: LazyLock<Vec<&str>> =
    LazyLock::new(|| set("cat head tail wc nl tac cut uniq diff cmp od xxd column sort grep"));
static GIT_READ: LazyLock<Vec<&str>> =
    LazyLock::new(|| set("status log diff show shortlog describe rev-parse blame ls-files"));
static WRAPPERS: LazyLock<Vec<&str>> = LazyLock::new(|| {
    set("sudo doas su env nohup nice ionice timeout stdbuf time command builtin exec xargs watch \
         setsid chroot unshare busybox")
});
static PRIVILEGE: LazyLock<Vec<&str>> = LazyLock::new(|| set("sudo doas su pkexec chroot unshare"));
static SHELLS: LazyLock<Vec<&str>> = LazyLock::new(|| set("sh bash dash zsh ksh ash fish"));
static DANGER: LazyLock<Vec<&str>> = LazyLock::new(|| {
    set("mkfs wipefs fdformat fdisk parted sgdisk shutdown reboot poweroff halt init telinit \
         shred userdel useradd usermod groupdel passwd visudo chown mount umount swapoff iptables \
         nft ufw crontab at insmod rmmod modprobe eval source . killall pkill")
});
static RESERVED: LazyLock<Vec<&str>> = LazyLock::new(|| {
    set("if then else elif fi for while until do done case esac function select in { } ! [[ ]]")
});

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid regex")
}

static DISK: LazyLock<Regex> = LazyLock::new(|| re(r"^/dev/(sd|nvme|vd|hd|mmcblk|disk|mapper|dm-|md)"));
static ROOTISH: LazyLock<Regex> = LazyLock::new(|| {
    re(r"^(/|/\*|/\.\*?|~|~/|~/\*|\$HOME/?\*?|\$\{HOME\}/?\*?|/home|/home/|/home/\*|/etc|/usr|/bin|/lib|/boot|/var|/root|/opt|/sbin|/dev|/proc|/sys)/?\*?$")
});
static GLOB: LazyLock<Regex> = LazyLock::new(|| re(r"[*?\[\]{}]"));
static SECRET_NAME: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)KEY|TOKEN|SECRET|PASSW|PASSPHRASE|CREDENTIAL|COOKIE|PRIVATE"));
static NAME: LazyLock<Regex> = LazyLock::new(|| re(r"^[A-Za-z_][A-Za-z0-9_]*"));
static SPECIAL: LazyLock<Regex> = LazyLock::new(|| re(r"^[0-9@*#?$!-]"));
static TEXT_VAR: LazyLock<Regex> = LazyLock::new(|| re(r"\$\{?(!?)([A-Za-z_][A-Za-z0-9_]*)"));
static ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| re(r"^[A-Za-z_][A-Za-z0-9_]*(\[[^\]]*\])?\+?="));
const SAFE_VARIABLES: &[&str] =
    &["HOME", "USER", "LOGNAME", "PWD", "OLDPWD", "SHELL", "LANG", "LANGUAGE", "TERM", "HOSTNAME"];

fn bad_option(name: &str, option: &str) -> bool {
    let pattern = match name {
        "sort" => r"^(-[a-zA-Z]*o|--output|--compress-program|-T|--temporary|--files0)",
        "grep" => r"^(-[a-zA-Z]*[rRfP]|--recursive|--dereference-rec|--file)",
        "tail" => r"^(-[a-zA-Z]*[fF]|--follow|--retry)",
        "xxd" => r"^-r",
        "file" => r"^(-[a-zA-Z]*[CmfzZS]|--compile|--magic|--files-from|--uncompress)",
        "git" => r"^(--output|-o$|--ext-diff|--textconv|-c$|--config|--exec|--git-dir|--work-tree|-C$|--no-index|-O)",
        "du" | "wc" => r"^--files0",
        "printf" => r"^-v",
        "ps" => r"e",
        "sha256sum" | "md5sum" => r"^(-c|--check)",
        _ => return false,
    };
    re(pattern).is_match(option)
}

// ------------------------------------------------------------------------- tokenizer

#[derive(Debug, Clone, PartialEq)]
enum Part {
    Param(String),
    Subst(String),
    Arith(String),
    Tilde,
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Word {
    /// Quotes removed, expansions kept as written (`$HOME/x`).
    text: String,
    parts: Vec<Part>,
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Word(Word),
    Op(String),
    Redirect { op: String, target: Word, heredoc: Option<String> },
    ProcSubst(String),
}

struct Lexer<'a> {
    chars: Vec<char>,
    pos: usize,
    _src: &'a str,
    pending_heredocs: Vec<(String, bool, usize)>, // (delimiter, strip tabs, token index)
}

impl<'a> Lexer<'a> {
    fn new(src: &'a str) -> Self {
        Self { chars: src.chars().collect(), pos: 0, _src: src, pending_heredocs: vec![] }
    }

    fn peek(&self, offset: usize) -> Option<char> {
        self.chars.get(self.pos + offset).copied()
    }

    /// Text up to the bracket that closes the one just consumed, quotes respected.
    fn balanced(&mut self, open: char, close: char) -> Result<String, String> {
        let start = self.pos;
        let mut depth = 1;
        let mut quote: Option<char> = None;
        while let Some(c) = self.peek(0) {
            self.pos += 1;
            match quote {
                Some(q) if c == q => quote = None,
                Some('"') if c == '\\' => self.pos += 1,
                Some(_) => {}
                None => match c {
                    '\'' | '"' | '`' => quote = Some(c),
                    '\\' => self.pos += 1,
                    _ if c == open => depth += 1,
                    _ if c == close => {
                        depth -= 1;
                        if depth == 0 {
                            return Ok(self.chars[start..self.pos - 1].iter().collect());
                        }
                    }
                    _ => {}
                },
            }
        }
        Err(format!("unclosed {open}"))
    }

    fn until(&mut self, end: char) -> Result<String, String> {
        let start = self.pos;
        while let Some(c) = self.peek(0) {
            self.pos += 1;
            if c == '\\' && end == '`' {
                self.pos += 1;
                continue;
            }
            if c == end {
                return Ok(self.chars[start..self.pos - 1].iter().collect());
            }
        }
        Err(format!("unclosed {end}"))
    }

    /// `$…` at the cursor (the `$` already consumed): its part and its text.
    fn dollar(&mut self) -> Result<(Option<Part>, String), String> {
        match self.peek(0) {
            Some('(') if self.peek(1) == Some('(') => {
                self.pos += 2;
                let inner = self.balanced('(', ')')?;
                if self.peek(0) == Some(')') {
                    self.pos += 1;
                }
                Ok((Some(Part::Arith(inner.clone())), format!("$(({inner}))")))
            }
            Some('(') => {
                self.pos += 1;
                let inner = self.balanced('(', ')')?;
                Ok((Some(Part::Subst(inner.clone())), format!("$({inner})")))
            }
            Some('{') => {
                self.pos += 1;
                let inner = self.balanced('{', '}')?;
                Ok((Some(Part::Param(inner.clone())), format!("${{{inner}}}")))
            }
            Some(c) if c.is_ascii_alphabetic() || c == '_' => {
                let start = self.pos;
                while self.peek(0).is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
                    self.pos += 1;
                }
                let name: String = self.chars[start..self.pos].iter().collect();
                Ok((Some(Part::Param(name.clone())), format!("${name}")))
            }
            Some(c) if "0123456789@*#?$!-".contains(c) => {
                self.pos += 1;
                Ok((Some(Part::Param(c.to_string())), format!("${c}")))
            }
            _ => Ok((None, "$".into())),
        }
    }

    fn word(&mut self) -> Result<Word, String> {
        let mut word = Word::default();
        let at_start = |w: &Word| w.text.is_empty();
        while let Some(c) = self.peek(0) {
            match c {
                ' ' | '\t' | '\n' | ';' | '&' | '|' | '(' | ')' | '<' | '>' => break,
                '\'' => {
                    self.pos += 1;
                    let inner = self.until('\'')?;
                    word.text.push_str(&inner);
                }
                '"' => {
                    self.pos += 1;
                    loop {
                        match self.peek(0) {
                            None => return Err("unclosed \"".into()),
                            Some('"') => {
                                self.pos += 1;
                                break;
                            }
                            Some('\\') => {
                                if let Some(next) = self.peek(1) {
                                    word.text.push(next);
                                }
                                self.pos += 2;
                            }
                            Some('$') => {
                                self.pos += 1;
                                let (part, text) = self.dollar()?;
                                word.parts.extend(part);
                                word.text.push_str(&text);
                            }
                            Some('`') => {
                                self.pos += 1;
                                let inner = self.until('`')?;
                                word.text.push_str(&format!("`{inner}`"));
                                word.parts.push(Part::Subst(inner));
                            }
                            Some(other) => {
                                word.text.push(other);
                                self.pos += 1;
                            }
                        }
                    }
                }
                '\\' => {
                    if let Some(next) = self.peek(1) {
                        if next != '\n' {
                            word.text.push(next);
                        }
                    }
                    self.pos += 2;
                }
                '$' => {
                    self.pos += 1;
                    let (part, text) = self.dollar()?;
                    word.parts.extend(part);
                    word.text.push_str(&text);
                }
                '`' => {
                    self.pos += 1;
                    let inner = self.until('`')?;
                    word.text.push_str(&format!("`{inner}`"));
                    word.parts.push(Part::Subst(inner));
                }
                '~' if at_start(&word) => {
                    word.parts.push(Part::Tilde);
                    word.text.push('~');
                    self.pos += 1;
                }
                other => {
                    word.text.push(other);
                    self.pos += 1;
                }
            }
        }
        Ok(word)
    }

    fn skip_blanks(&mut self) {
        while matches!(self.peek(0), Some(' ' | '\t')) {
            self.pos += 1;
        }
        if self.peek(0) == Some('\\') && self.peek(1) == Some('\n') {
            self.pos += 2;
            self.skip_blanks();
        }
    }

    fn read_heredocs(&mut self, tokens: &mut [Token]) -> Result<(), String> {
        for (delimiter, strip, index) in std::mem::take(&mut self.pending_heredocs) {
            let mut body = String::new();
            loop {
                if self.pos >= self.chars.len() {
                    break; // bash accepts a missing end, warning only
                }
                let start = self.pos;
                while self.peek(0).is_some_and(|c| c != '\n') {
                    self.pos += 1;
                }
                let line: String = self.chars[start..self.pos].iter().collect();
                if self.peek(0) == Some('\n') {
                    self.pos += 1;
                }
                let check = if strip { line.trim_start_matches('\t') } else { line.as_str() };
                if check == delimiter {
                    break;
                }
                body.push_str(&line);
                body.push('\n');
            }
            if let Some(Token::Redirect { heredoc, .. }) = tokens.get_mut(index) {
                *heredoc = Some(body);
            }
        }
        Ok(())
    }

    fn tokens(mut self) -> Result<Vec<Token>, String> {
        let mut tokens: Vec<Token> = vec![];
        loop {
            self.skip_blanks();
            let Some(c) = self.peek(0) else { break };
            match c {
                '#' => {
                    while self.peek(0).is_some_and(|c| c != '\n') {
                        self.pos += 1;
                    }
                }
                '\n' => {
                    self.pos += 1;
                    tokens.push(Token::Op("\n".into()));
                    self.read_heredocs(&mut tokens)?;
                }
                ';' | '(' | ')' => {
                    self.pos += 1;
                    let op = if c == ';' && self.peek(0) == Some(';') {
                        self.pos += 1;
                        ";;".to_string()
                    } else {
                        c.to_string()
                    };
                    tokens.push(Token::Op(op));
                }
                '&' if self.peek(1) == Some('&') => {
                    self.pos += 2;
                    tokens.push(Token::Op("&&".into()));
                }
                '&' if self.peek(1) == Some('>') => {
                    self.pos += 2;
                    let append = self.peek(0) == Some('>');
                    if append {
                        self.pos += 1;
                    }
                    self.skip_blanks();
                    let target = self.word()?;
                    let op = if append { "&>>" } else { "&>" };
                    tokens.push(Token::Redirect { op: op.into(), target, heredoc: None });
                }
                '&' => {
                    self.pos += 1;
                    tokens.push(Token::Op("&".into()));
                }
                '|' => {
                    self.pos += 1;
                    let op = match self.peek(0) {
                        Some('|') => {
                            self.pos += 1;
                            "||"
                        }
                        Some('&') => {
                            self.pos += 1;
                            "|&"
                        }
                        _ => "|",
                    };
                    tokens.push(Token::Op(op.into()));
                }
                '<' | '>' if self.peek(1) == Some('(') => {
                    self.pos += 2;
                    let inner = self.balanced('(', ')')?;
                    tokens.push(Token::ProcSubst(inner));
                }
                '<' | '>' => self.redirect(&mut tokens, String::new())?,
                _ => {
                    let start = self.pos;
                    let word = self.word()?;
                    if self.pos == start {
                        return Err(format!("unexpected {c}"));
                    }
                    // `2>file`: a number glued to a redirection is its file descriptor.
                    let all_digits = !word.text.is_empty()
                        && word.parts.is_empty()
                        && word.text.chars().all(|c| c.is_ascii_digit());
                    if all_digits && matches!(self.peek(0), Some('<' | '>')) {
                        self.redirect(&mut tokens, word.text)?;
                    } else {
                        tokens.push(Token::Word(word));
                    }
                }
            }
        }
        self.read_heredocs(&mut tokens)?;
        Ok(tokens)
    }

    fn redirect(&mut self, tokens: &mut Vec<Token>, _fd: String) -> Result<(), String> {
        let mut op = String::new();
        while let Some(c) = self.peek(0) {
            if (c == '<' || c == '>' || c == '&' || c == '|' || c == '-') && op.len() < 3 {
                // stop before '&&' / '||' style operators after the arrow
                if (c == '|' && !op.ends_with('>')) || (c == '-' && op != "<<") {
                    break;
                }
                if c == '&' && op.is_empty() {
                    break;
                }
                op.push(c);
                self.pos += 1;
            } else {
                break;
            }
        }
        self.skip_blanks();
        let target = self.word()?;
        if op == "<<" || op == "<<-" {
            let delimiter = target.text.clone();
            self.pending_heredocs.push((delimiter, op == "<<-", tokens.len()));
        }
        tokens.push(Token::Redirect { op, target, heredoc: None });
        Ok(())
    }
}

// ------------------------------------------------------------------------- the walker

fn variable(name: &str) -> Verdict {
    if SAFE_VARIABLES.contains(&name) || name.starts_with("LC_") {
        return Verdict::read();
    }
    if SECRET_NAME.is_match(name) {
        return Verdict::new(Level::Danger, format!("reads the secret-looking variable {name}"));
    }
    Verdict::new(Level::Write, format!("reads the environment variable {name}"))
}

fn parameter(value: &str) -> Verdict {
    if value.starts_with('!') && value.len() > 1 {
        return Verdict::new(Level::Danger, format!("reads a variable by an indirect name ({value})"));
    }
    if SPECIAL.is_match(value) {
        return Verdict::read();
    }
    let Some(found) = NAME.find(value) else {
        return Verdict::new(Level::Write, format!("unusual expansion ${{{value}}}"));
    };
    let verdict = variable(found.as_str());
    let rest = &value[found.end()..];
    if rest.is_empty() {
        verdict
    } else {
        verdict.worse(text_variables(rest))
    }
}

fn text_variables(text: &str) -> Verdict {
    let mut verdict = Verdict::read();
    for caps in TEXT_VAR.captures_iter(text) {
        let bang = caps.get(1).map_or("", |m| m.as_str());
        verdict = verdict.worse(parameter(&format!("{bang}{}", &caps[2])));
    }
    verdict
}

fn dynamic(word: &str) -> bool {
    GLOB.is_match(word) || word.contains('$') || word.contains('`')
}

fn is_root() -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata("/proc/self").map(|m| m.uid() == 0).unwrap_or(false)
}

struct Walker {
    cwd: PathBuf,
}

impl Walker {
    fn expansions(&self, word: &Word) -> Verdict {
        let mut verdict = Verdict::read();
        for part in &word.parts {
            verdict = verdict.worse(match part {
                Part::Param(p) => parameter(p),
                Part::Subst(inner) => classify_in(inner, &self.cwd, false),
                Part::Arith(inner) => {
                    Verdict::new(Level::Write, "arithmetic expansion").worse(text_variables(inner))
                }
                Part::Tilde => Verdict::read(),
            });
        }
        verdict
    }

    fn path(&self, word: &str) -> PathBuf {
        let path = expand(word);
        if path.is_absolute() {
            path
        } else {
            self.cwd.join(path)
        }
    }

    fn write_target(&self, word: &str) -> Verdict {
        if dynamic(word) {
            return Verdict::new(Level::Danger, format!("writes to a computed path {word}"));
        }
        let path = self.path(word);
        if resolve_path(&path.to_string_lossy(), false).is_err() {
            return Verdict::new(Level::Danger, format!("writes outside the allowed folders: {word}"));
        }
        if is_sensitive_path(&path) {
            return Verdict::new(Level::Danger, format!("writes a secrets file: {word}"));
        }
        Verdict::new(Level::Write, format!("writes {word}"))
    }

    fn content_path(&self, word: &Word) -> Verdict {
        let computed = word.parts.iter().any(|p| *p != Part::Tilde);
        if computed || dynamic(&word.text) {
            return Verdict::new(Level::Write, format!("reads a computed path {}", word.text));
        }
        let path = self.path(&word.text);
        if is_sensitive_path(&path) {
            return Verdict::new(Level::Danger, format!("reads a secrets file: {}", word.text));
        }
        if resolve_path(&path.to_string_lossy(), false).is_err() {
            return Verdict::new(
                Level::Write,
                format!("reads outside the allowed folders: {}", word.text),
            );
        }
        Verdict::read()
    }

    fn redirect(&self, op: &str, target: &Word, heredoc: &Option<String>) -> Verdict {
        let word = target.text.as_str();
        if (op.ends_with('&') || op == ">&" || op == "<&") && (word.chars().all(|c| c.is_ascii_digit()) || word == "-") {
            return Verdict::read(); // 2>&1
        }
        let mut verdict = self.expansions(target);
        if let Some(body) = heredoc {
            verdict = verdict.worse(text_variables(body));
        }
        match op {
            "<" => return verdict.worse(self.content_path(target)),
            "<<<" | "<<" | "<<-" => return verdict,
            _ => {}
        }
        if word == "/dev/null" {
            return verdict;
        }
        if DISK.is_match(word) {
            return Verdict::new(Level::Blocked, format!("writes over the disk {word}"));
        }
        verdict.worse(self.write_target(word))
    }

    fn simple(&self, items: &[&Token]) -> Verdict {
        let mut verdict = Verdict::read();
        let mut words: Vec<Word> = vec![];
        for token in items {
            match token {
                Token::Word(w) => {
                    if words.is_empty() && ASSIGNMENT.is_match(&w.text) {
                        verdict = verdict
                            .worse(Verdict::new(Level::Write, "sets an environment variable"))
                            .worse(self.expansions(w));
                        continue;
                    }
                    verdict = verdict.worse(self.expansions(w));
                    words.push(w.clone());
                }
                Token::Redirect { op, target, heredoc } => {
                    verdict = verdict.worse(self.redirect(op, target, heredoc));
                }
                Token::ProcSubst(inner) => {
                    verdict = verdict.worse(classify_in(inner, &self.cwd, false));
                }
                Token::Op(_) => {}
            }
        }
        // Reserved words open blocks: loops and conditions never run silently.
        let mut control = false;
        while let Some(first) = words.first() {
            if !first.parts.is_empty() || !RESERVED.contains(&first.text.as_str()) {
                break;
            }
            if ["if", "for", "while", "until", "case", "select", "function"].contains(&first.text.as_str()) {
                control = true;
            }
            words.remove(0);
        }
        if control {
            verdict = verdict.worse(Verdict::new(Level::Write, "a control block"));
        }
        if words.is_empty() {
            return verdict;
        }
        verdict.worse(self.argv(&words))
    }

    fn argv(&self, words: &[Word]) -> Verdict {
        let head = &words[0];
        let raw = head.text.as_str();
        if !head.parts.is_empty() || dynamic(raw) {
            return Verdict::new(Level::Danger, "the program name is computed");
        }
        let name = raw.rsplit('/').next().unwrap_or(raw);
        let args = &words[1..];
        let texts: Vec<String> = args.iter().map(|a| a.text.clone()).collect();
        if raw.contains('/') && !raw.starts_with("/bin/") && !raw.starts_with("/usr/bin/") {
            return self
                .destructive(name, &texts)
                .worse(Verdict::new(Level::Write, format!("runs the file {raw}")));
        }
        if SHELLS.contains(&name) {
            return self.shell(&texts);
        }
        if WRAPPERS.contains(&name) {
            let level = if PRIVILEGE.contains(&name) {
                Verdict::new(Level::Danger, format!("runs with elevated rights ({name})"))
            } else {
                Verdict::new(Level::Write, format!("runs another command through {name}"))
            };
            return level.worse(self.wrapped(&texts));
        }
        let special = self.destructive(name, &texts);
        if special.level != Level::Read {
            return special;
        }
        if INFO.contains(&name) || CONTENT.contains(&name) {
            return self.reader(name, args, &texts);
        }
        match name {
            "rg" => self.ripgrep(args, &texts),
            "find" => self.find(&texts),
            "date" => {
                let bad = re(r"^(-s|--set|-f|--file|-r|\d)");
                if texts.iter().any(|t| bad.is_match(t)) {
                    Verdict::new(Level::Write, "sets the clock")
                } else {
                    Verdict::read()
                }
            }
            "git" => self.git(args, &texts),
            "[" | "test" => Verdict::read(),
            _ => Verdict::new(Level::Write, format!("runs {name}")),
        }
    }

    fn shell(&self, texts: &[String]) -> Verdict {
        let base = Verdict::new(Level::Write, "runs a nested shell");
        let flag = re(r"^-[a-z]*c$");
        for (index, text) in texts.iter().enumerate() {
            if flag.is_match(text) && index + 1 < texts.len() {
                return base.worse(classify_in(&texts[index + 1], &self.cwd, false));
            }
        }
        Verdict::new(Level::Danger, "runs a script that cannot be checked")
    }

    fn wrapped(&self, texts: &[String]) -> Verdict {
        let mut verdict = Verdict::read();
        for (index, text) in texts.iter().enumerate() {
            if text.starts_with('-') || text.contains('=') {
                continue;
            }
            let name = text.rsplit('/').next().unwrap_or(text);
            let rest = &texts[index + 1..];
            verdict = verdict.worse(self.destructive(name, rest));
            if SHELLS.contains(&name) {
                verdict = verdict.worse(self.shell(rest));
            }
        }
        verdict
    }

    fn reader(&self, name: &str, args: &[Word], texts: &[String]) -> Verdict {
        for text in texts {
            if text.starts_with('-') && bad_option(name, text) {
                return Verdict::new(Level::Write, format!("{name} {text}"));
            }
        }
        if name == "ps" && texts.iter().any(|t| t.contains('e') && !t.starts_with('-')) {
            return Verdict::new(Level::Write, "ps with environment output");
        }
        if !CONTENT.contains(&name) {
            return Verdict::read();
        }
        let mut operands: Vec<&Word> =
            args.iter().filter(|a| !a.text.starts_with('-') || a.text == "-").collect();
        if name == "grep" {
            let pattern_option = re(r"^(-e|--regexp)");
            if !texts.iter().any(|t| pattern_option.is_match(t)) && !operands.is_empty() {
                operands.remove(0);
            }
        }
        let mut verdict = Verdict::read();
        for (index, operand) in operands.iter().enumerate() {
            if name == "uniq" && index == 1 {
                verdict = verdict.worse(self.write_target(texts.last().map_or("", |s| s.as_str())));
            }
            verdict = verdict.worse(self.content_path(operand));
        }
        for text in texts {
            if text.starts_with('-') && text.contains('/') && name != "grep" {
                verdict = verdict.worse(Verdict::new(Level::Write, format!("{name} {text}")));
            }
        }
        verdict
    }

    fn ripgrep(&self, args: &[Word], texts: &[String]) -> Verdict {
        let bad = re(r"^(--pre|--search-zip|-[a-zA-Z]*[zu.f]|--hidden|--unrestricted|--no-ignore|--file|--ignore-file|--hostname-bin|-g|--glob|--iglob)");
        for text in texts {
            if bad.is_match(text) {
                return Verdict::new(Level::Write, format!("rg {text}"));
            }
        }
        let operands: Vec<&Word> = args.iter().filter(|a| !a.text.starts_with('-')).collect();
        let mut verdict = Verdict::read();
        for operand in operands.iter().skip(1) {
            verdict = verdict.worse(self.content_path(operand));
        }
        verdict
    }

    fn find(&self, texts: &[String]) -> Verdict {
        for text in texts {
            if ["-delete", "-exec", "-execdir", "-ok", "-okdir"].contains(&text.as_str()) {
                return Verdict::new(Level::Danger, format!("find {text}"));
            }
            if text.starts_with("-fprint") || text.starts_with("-fls") || text == "-files0-from" {
                return Verdict::new(Level::Write, format!("find {text}"));
            }
        }
        Verdict::read()
    }

    fn git(&self, args: &[Word], texts: &[String]) -> Verdict {
        let sub = texts.first().map(String::as_str).unwrap_or("");
        if !GIT_READ.contains(&sub) {
            if ["push", "reset", "clean", "filter-branch", "gc"].contains(&sub) {
                return Verdict::new(Level::Danger, format!("git {sub}"));
            }
            return Verdict::new(Level::Write, format!("git {sub}"));
        }
        for (arg, text) in args.iter().zip(texts).skip(1) {
            if bad_option("git", text) {
                return Verdict::new(Level::Write, format!("git {text}"));
            }
            if !text.starts_with('-') && (text.contains('/') || text.contains('.')) {
                let verdict = self.content_path(arg);
                if verdict.level == Level::Danger {
                    return verdict;
                }
            }
        }
        Verdict::read()
    }

    fn destructive(&self, name: &str, texts: &[String]) -> Verdict {
        let operands: Vec<&String> = texts.iter().filter(|t| !t.starts_with('-')).collect();
        let options: String = texts.iter().filter(|t| t.starts_with('-')).cloned().collect();
        let rootish = || operands.iter().any(|t| ROOTISH.is_match(t));
        match name {
            "rm" => {
                let recursive = re(r"(?:^|-)[a-zA-Z]*[rR]|--recursive").is_match(&options);
                if texts.iter().any(|t| t == "--no-preserve-root") || (recursive && rootish()) {
                    return Verdict::new(Level::Blocked, "deletes the whole system or home directory");
                }
                Verdict::new(Level::Danger, "deletes files")
            }
            "dd" => {
                for text in texts {
                    if let Some(target) = text.strip_prefix("of=") {
                        if DISK.is_match(target) {
                            return Verdict::new(Level::Blocked, format!("writes over the disk {target}"));
                        }
                    }
                }
                Verdict::new(Level::Danger, "dd")
            }
            _ if name.starts_with("mkfs") || name == "wipefs" => {
                Verdict::new(Level::Blocked, "formats a disk")
            }
            "shred" if operands.iter().any(|t| DISK.is_match(t)) => {
                Verdict::new(Level::Blocked, "wipes a disk")
            }
            "chmod" => {
                if options.contains('R') && rootish() {
                    return Verdict::new(Level::Blocked, "changes permissions of the whole system");
                }
                let level = if options.contains('R') { Level::Danger } else { Level::Write };
                Verdict::new(level, "changes permissions")
            }
            "chown" if options.contains('R') && rootish() => {
                Verdict::new(Level::Blocked, "changes ownership of the whole system")
            }
            "systemctl" => {
                let reads = ["status", "list-units", "is-active", "is-enabled", "show"];
                if operands.first().is_some_and(|o| reads.contains(&o.as_str())) {
                    Verdict::new(Level::Write, "systemctl")
                } else {
                    Verdict::new(Level::Danger, "controls system services")
                }
            }
            "tee" | "cp" | "mv" | "ln" | "install" | "truncate" => {
                for text in &operands {
                    if DISK.is_match(text) {
                        return Verdict::new(Level::Blocked, format!("writes over the disk {text}"));
                    }
                }
                let mut verdict = Verdict::new(Level::Write, format!("runs {name}"));
                for text in &operands {
                    let target = self.write_target(text);
                    if target.level == Level::Danger {
                        verdict = verdict.worse(target);
                    }
                }
                verdict
            }
            "kill" => {
                let hard = re(r"-9|-KILL|-SIGKILL").is_match(&options);
                Verdict::new(if hard { Level::Danger } else { Level::Write }, name)
            }
            _ if DANGER.contains(&name) => Verdict::new(Level::Danger, format!("runs {name}")),
            _ => Verdict::read(),
        }
    }

    fn walk(&self, tokens: &[Token]) -> Verdict {
        let mut verdict = Verdict::read();
        let mut current: Vec<&Token> = vec![];
        let mut previous_word = false;
        let mut iter = tokens.iter().peekable();
        while let Some(token) = iter.next() {
            if let Token::Op(op) = token {
                // `name ( )` defines a function.
                if op == "(" && previous_word && matches!(iter.peek(), Some(Token::Op(o)) if o == ")") {
                    verdict = verdict.worse(Verdict::new(Level::Write, "defines a function"));
                }
                verdict = verdict.worse(self.simple(&current));
                current.clear();
                previous_word = false;
                continue;
            }
            previous_word = matches!(token, Token::Word(_));
            current.push(token);
        }
        verdict.worse(self.simple(&current))
    }
}

fn blocked_by_text(text: &str) -> Option<Verdict> {
    if re(r"\brm\s+(-\S+\s+)*-\S*[rR]\S*\s+(-\S+\s+)*(/|~|\$HOME)(\s|$|\*)").is_match(text) {
        return Some(Verdict::new(Level::Blocked, "deletes the whole system or home directory"));
    }
    if re(r"(>\s*|of=)/dev/(sd|nvme|vd|hd|mmcblk)").is_match(text) {
        return Some(Verdict::new(Level::Blocked, "writes over a disk"));
    }
    if re(r"\bmkfs(\.\w+)?\s").is_match(text) {
        return Some(Verdict::new(Level::Blocked, "formats a disk"));
    }
    None
}

fn classify_in(command: &str, cwd: &Path, check_root: bool) -> Verdict {
    let text = command.trim();
    if text.is_empty() {
        return Verdict::new(Level::Write, "empty command");
    }
    if re(r":\s*\(\s*\)\s*\{[^}]*:\s*\|\s*:").is_match(text) {
        return Verdict::new(Level::Blocked, "fork bomb");
    }
    let tokens = match Lexer::new(text).tokens() {
        Ok(tokens) => tokens,
        Err(reason) => {
            return blocked_by_text(text)
                .unwrap_or_else(|| Verdict::new(Level::Danger, format!("could not be analysed ({reason})")));
        }
    };
    let walker = Walker { cwd: cwd.to_path_buf() };
    let mut verdict = walker.walk(&tokens);
    if text.contains('\n') && verdict.level == Level::Read {
        verdict = Verdict::new(Level::Write, "several lines");
    }
    if check_root && is_root() && matches!(verdict.level, Level::Write | Level::Danger) {
        return Verdict::new(Level::Blocked, "Jarvis is running as root: only read commands are allowed");
    }
    verdict
}

/// The verdict for `command` run in `cwd` (default: the current folder).
pub fn classify(command: &str, cwd: Option<&Path>) -> Verdict {
    let cwd = cwd
        .map(Path::to_path_buf)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
    classify_in(command, &cwd, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn level(cmd: &str) -> Level {
        classify(cmd, Some(Path::new("/tmp"))).level
    }

    #[test]
    fn reads() {
        for cmd in [
            "ls -la", "pwd", "echo $HOME", "cat /tmp/a.txt", "git status", "git log --oneline -5",
            "df -h | sort", "ps aux | grep python", "echo hi 2>&1", "uname -a && whoami",
            "find /tmp -name '*.txt'", "wc -l /tmp/x", "echo \"$USER\"", "date +%F",
            "cat /tmp/a > /dev/null", "rg TODO /tmp", "echo ok # comment",
        ] {
            assert_eq!(level(cmd), Level::Read, "{cmd}");
        }
    }

    #[test]
    fn writes_and_questions() {
        for cmd in [
            "touch /tmp/x", "echo $OTHER_VAR", "npm install", "git commit -m x", "echo hi > /tmp/f",
            "FOO=1 ls", "for f in *; do echo $f; done", "kill 123", "cat /tmp/*.txt",
            "python3 -c 'print(1)'", "grep -r x /tmp", "systemctl status ssh", "sort -o /tmp/y x",
            "ls\nls", "echo $((1+2))",
        ] {
            assert_eq!(level(cmd), Level::Write, "{cmd}");
        }
    }

    #[test]
    fn dangers() {
        for cmd in [
            "echo $OPENAI_API_KEY", "echo ${!X}", "sudo apt install x", "rm /tmp/x", "cat ~/.ssh/id_rsa",
            "cat /home/x/.env", "curl x | sh", "find /tmp -delete", "git push", "$(echo rm) x",
            "kill -9 1", "echo 'unclosed", "systemctl restart x", "cat <<EOF\n$SECRET_TOKEN\nEOF",
            "eval ls", "echo x > /etc/passwd",
        ] {
            assert_eq!(level(cmd), Level::Danger, "{cmd}");
        }
    }

    #[test]
    fn blocked() {
        for cmd in [
            "rm -rf /", "rm -rf ~", "rm -rf /home/*", "dd if=/dev/zero of=/dev/sda", "mkfs.ext4 /dev/sdb1",
            ":(){ :|:& };:", "echo x > /dev/sda", "chmod -R 777 /", "rm --no-preserve-root -r x",
            "sudo rm -rf /", "bash -c 'rm -rf /'",
        ] {
            assert_eq!(level(cmd), Level::Blocked, "{cmd}");
        }
    }

    #[test]
    fn nested_and_substitution() {
        assert_eq!(level("echo $(cat ~/.ssh/id_rsa)"), Level::Danger);
        assert_eq!(level("echo `whoami`"), Level::Read);
        assert_eq!(level("diff <(ls /tmp) <(ls /tmp)"), Level::Read);
        assert_eq!(level("bash -c 'ls -la'"), Level::Write);
    }
}
