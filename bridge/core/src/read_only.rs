//! Which commands count as only reading, so that an agent may run them before Proceed and a Director always, and
//! which paths lie inside a project's folder.
//!
//! The rule refuses by default. A command is split into words once, the way its shell does it, and everything after
//! goes by those words. A program must be one that reads, and each option one that is listed for it below: an option
//! nobody listed, a long one written short or a bundle with an unknown letter in it is refused, whatever it does. So a
//! way of writing nobody thought of is refused too, and the agent is told to write it plainly ([`UNCLEAR`]).
//!
//! On a project shared with other people a command is held to the folder as well: every word that is no option's name
//! is taken for a path, links on the way are followed, and one that leads outside is refused. Only what is searched for,
//! and a few values of git's, are known to be none.

use crate::vault::Shell;
use serde_json::Value;
use std::{
    io::ErrorKind,
    iter::Peekable,
    path::{Component, Path, PathBuf},
    str::Chars,
};

/// What an agent is told of a command that was refused only for how it is written.
pub(crate) const UNCLEAR: &str = "The Bridge Service can't tell that the command you just gave only reads, so it did not run. \
    Write it plainly and run it again: one program, or a pipe of them, with each word plain or in quotes as a whole, or a long option with its whole value in quotes, as in --format=\"%h %s\", \
    and only usual options, long ones spelled out. Leave out semicolons, chained commands, script blocks, variables and redirection, and in Bash a backslash outside quotes.";

/// Where a command would run.
#[derive(Clone, Copy)]
pub(crate) struct Place<'a> {
    pub shell: Shell,
    /// The project's folder, where the command starts.
    pub folder: &'a str,
    /// Nothing outside the folder may be read: the project is shared with other people.
    pub held: bool,
}

/// Why a command doesn't count as reading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    /// It runs something that isn't known to only read.
    Changes,
    /// It runs programs that read, written so that what they would do can't be told. Written plainly, it may pass.
    Unclear,
    /// It reads outside the folder it is held to, or in another computer's.
    Outside,
}

/// Why a command doesn't count as reading, if it doesn't.
pub(crate) fn refused(command: &str, place: &Place) -> Option<Refused> {
    match reads(command, place) {
        Ok(()) => None,
        // Writing it again only helps where everything it runs is known to read.
        Err(Refused::Unclear) if !names_readers(command) => Some(Refused::Changes),
        Err(why) => Some(why),
    }
}

/// The same for a command Claude Code gives, whose tool names the shell.
pub(crate) fn claude_refused(tool: &str, input: &Value, folder: &str, held: bool) -> Option<Refused> {
    let shell = if tool == "PowerShell" { Shell::PowerShell } else { Shell::Bash };
    refused(input["command"].as_str().unwrap_or_default(), &Place { shell, folder, held })
}

fn reads(command: &str, place: &Place) -> Result<(), Refused> {
    let programs = split(command, place.shell).ok_or(Refused::Unclear)?;
    programs.iter().enumerate().try_for_each(|(at, words)| program_reads(words, at == 0, place))
}

// ---------------------------------------------------------------------------
// The words a shell makes of a command
// ---------------------------------------------------------------------------

/// One word as the program gets it, its quotes taken off.
struct Word {
    text: String,
    /// It stood in quotes as a whole, or is a long option whose value did, so the shell makes nothing else of it.
    quoted: bool,
    /// It goes on the list the word before it started, as in `-Include *.rs, *.toml`. Only PowerShell's own commands
    /// take one.
    joined: bool,
}

/// What a command never has here, in quotes either: redirection, chaining, variables, blocks and what a shell runs
/// on its own.
const NEVER: [char; 14] = ['\n', '\r', ';', '>', '<', '`', '$', '{', '}', '(', ')', '&', '@', '\0'];

/// What PowerShell takes for a quote or a dash besides the plain ones.
const POWERSHELL_TAKES: [char; 10] = ['‘', '’', '‚', '‛', '“', '”', '„', '–', '—', '―'];

/// The programs of a pipe with their words, or `None` where it can't be told what the shell makes of it.
fn split(command: &str, shell: Shell) -> Option<Vec<Vec<Word>>> {
    let command = command.trim();
    let powershell = shell == Shell::PowerShell;
    // The shells don't agree on what else parts words, so only a space and a tab may.
    let odd = |letter: char| (letter.is_control() || letter.is_whitespace()) && !matches!(letter, ' ' | '\t') || powershell && POWERSHELL_TAKES.contains(&letter);
    if command.is_empty() || command.contains(NEVER) || command.chars().any(odd) {
        return None;
    }
    let mut programs: Vec<Vec<Word>> = vec![Vec::new()];
    let mut letters = command.chars().peekable();
    let mut joined = false;
    while let Some(&letter) = letters.peek() {
        let words = programs.last_mut()?;
        let lists = powershell && words.first().is_some_and(|program| reader(shell, &program.text.to_ascii_lowercase()).is_some_and(|reader| reader.style == Style::Named));
        match letter {
            ' ' | '\t' => {
                letters.next();
            }
            '|' if joined => return None,
            '|' => {
                letters.next();
                programs.push(Vec::new());
            }
            ',' if lists => {
                if joined || words.len() < 2 {
                    return None;
                }
                joined = true;
                letters.next();
            }
            '"' | '\'' => {
                letters.next();
                let text = in_quotes(&mut letters, letter, powershell, lists)?;
                words.push(Word { text, quoted: true, joined: std::mem::take(&mut joined) });
            }
            _ => {
                let (mut text, mut quoted) = (String::new(), false);
                while let Some(next) = letters.next_if(|next| !matches!(next, ' ' | '\t' | '|') && !(lists && *next == ',')) {
                    match next {
                        // The one quote that may open inside a word: around the whole value of a long option.
                        '"' | '\'' if !lists && awaits_value(&text) => {
                            text.push_str(&in_quotes(&mut letters, next, powershell, lists)?);
                            quoted = true;
                            break;
                        }
                        '"' | '\'' => return None,
                        '\\' if !powershell => return None,
                        _ => text.push(next),
                    }
                }
                // A comment, zsh's path of a program, and PowerShell's mark that the rest goes on as it is.
                if text.starts_with(['#', '=']) || powershell && text.starts_with("--%") {
                    return None;
                }
                words.push(Word { text, quoted, joined: std::mem::take(&mut joined) });
            }
        }
    }
    (!joined).then_some(programs)
}

/// What stands between quotes, up to the closing one, or `None` where that is missing or doesn't end the word.
fn in_quotes(letters: &mut Peekable<Chars>, quote: char, powershell: bool, lists: bool) -> Option<String> {
    let mut text = String::new();
    loop {
        let inside = letters.next()?;
        if inside == quote {
            break;
        }
        // Between double quotes Bash takes a backslash off these two, and leaves every other one.
        let marked = if inside == '\\' && quote == '"' && !powershell { letters.next_if(|next| matches!(next, '"' | '\\')) } else { None };
        text.push(marked.unwrap_or(inside));
    }
    let ends = matches!(letters.peek(), None | Some(' ' | '\t' | '|')) || lists && letters.peek() == Some(&',');
    ends.then_some(text)
}

/// Whether a word so far is a long option up to its `=`, as in `--format="%h %s"`. Both shells hand that on as the
/// one word `--format=%h %s`.
fn awaits_value(text: &str) -> bool {
    let name = text.strip_prefix("--").and_then(|rest| rest.strip_suffix('='));
    name.is_some_and(|name| name.chars().all(|letter| letter.is_ascii_alphanumeric() || letter == '-'))
}

/// Whether PowerShell may hand a program other words than these. As measured with Windows PowerShell 5.1, it drops
/// an empty word, lets a quote or a last backslash in one end it early, parts a list at its spaces, and parts `-g*.rs`
/// at the dot.
fn passed_on_otherwise(word: &Word) -> bool {
    let text = word.text.as_str();
    let parted = |text: &str| {
        let list = text.starts_with(',') || text.split(',').skip(1).any(|part| part.is_empty() || part.starts_with('-'));
        list || text.starts_with('-') && !text.starts_with("--") && text.contains(['.', ':'])
    };
    text.is_empty() || text.contains('"') || text.ends_with('\\') && text.contains([' ', '\t']) || !word.quoted && parted(text)
}

/// Whether everything a command runs is known to read, going by the programs' names alone, however the rest of it is
/// written. It allows nothing: it only says which of two messages helps.
fn names_readers(command: &str) -> bool {
    let mut pieces = vec![String::new()];
    let (mut quote, mut before) = (None, ' ');
    let mut letters = command.chars().peekable();
    while let Some(letter) = letters.next() {
        // An `&` beside a `>` belongs to the redirection, as in `2>&1`.
        let parts = matches!(letter, '|' | ';' | '\n' | '\r') || letter == '&' && before != '>' && letters.peek() != Some(&'>');
        before = letter;
        match quote {
            Some(open) if open == letter => quote = None,
            None if matches!(letter, '"' | '\'') => quote = Some(letter),
            None if parts => {
                pieces.push(String::new());
                continue;
            }
            _ => {}
        }
        if let Some(piece) = pieces.last_mut() {
            piece.push(letter);
        }
    }
    let mut named = pieces.iter().filter(|piece| !piece.trim().is_empty()).peekable();
    named.peek().is_some()
        && named.all(|piece| {
            let mut words = piece.split_whitespace().map(|word| word.trim_matches(['"', '\'']));
            match words.next().unwrap_or_default().to_ascii_lowercase().as_str() {
                // Going to a folder first changes nothing, and is only never needed.
                "cd" | "chdir" | "sl" | "set-location" => true,
                "git" => {
                    while let Some(word) = words.next() {
                        match word {
                            "-c" | "-C" => {
                                words.next();
                            }
                            _ if word.starts_with('-') => {}
                            _ => return git_options(word).is_some(),
                        }
                    }
                    true
                }
                program => reader(Shell::Bash, program).or_else(|| reader(Shell::PowerShell, program)).is_some(),
            }
        })
}

// ---------------------------------------------------------------------------
// The programs that read, and the options of each that do
// ---------------------------------------------------------------------------

/// Options as they are listed below, parted by spaces: `-abc` for the letters a, b and c, and `--word` or, for
/// PowerShell's own commands, `-Word` for one that is spelled out. What follows an entry says what it takes:
/// - nothing: no value;
/// - `=`: a value, on it or as the next word;
/// - `?`: maybe a value, only on it;
/// - `@`: no value, and it walks through links, so it is refused where a command is held to the folder.
type Options = &'static [&'static str];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Takes {
    Nothing,
    Value,
    Maybe,
    Links,
}

/// How a program writes its options.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Style {
    /// `-n`, `-rn`, `-A5`, `--glob=x`, `--glob x`.
    Dashes,
    /// `/s`, `/c:x`: Windows' own programs.
    Slashes,
    /// `-Recurse`, `-Path x`, `-Path:x`, in any case: PowerShell's own commands.
    Named,
}

/// A program that only reads, as long as its options are among these.
struct Reader {
    style: Style,
    options: Options,
    /// It may come first in a pipe.
    starts: bool,
    /// It may come after another program, whose output it shapes. One that takes paths from there may not.
    shapes: bool,
    /// Its first word is what it looks for, unless an option says that.
    searches: bool,
}

const RG: Options = &["-0acFHhIilNnoPpqSsUuVvwx. -ABCdEefgjMmrTt= -L@
    --after-context= --auto-hybrid-regex --before-context= --binary --block-buffered --byte-offset --case-sensitive --color= --colors= --column
    --context-separator= --context= --count --count-matches --crlf --encoding= --engine= --field-context-separator= --field-match-separator=
    --file= --files --files-with-matches --files-without-match --fixed-strings --follow@ --glob-case-insensitive --glob= --heading --help --hidden
    --iglob= --ignore-case --ignore-file= --include-zero --invert-match --json --line-buffered --line-number --line-regexp --max-columns-preview
    --max-columns= --max-count= --max-depth= --max-filesize= --maxdepth= --mmap --multiline --multiline-dotall --no-binary --no-column --no-config
    --no-context-separator --no-filename --no-fixed-strings --no-follow --no-heading --no-hidden --no-ignore --no-ignore-dot --no-ignore-exclude
    --no-ignore-files --no-ignore-global --no-ignore-messages --no-ignore-parent --no-ignore-vcs --no-line-number --no-messages --no-mmap
    --no-require-git --no-stats --no-text --no-trim --no-unicode --null --null-data --one-file-system --only-matching --passthru --path-separator=
    --pcre2 --pretty --quiet --regexp= --replace= --smart-case --sort= --sortr= --stats --stop-on-nonmatch --text --threads= --trim --type-add=
    --type-clear= --type-list --type-not= --type= --unrestricted --version --vimgrep --with-filename --word-regexp"];

/// On a Mac `--context` takes its number only after an `=`, and the next word would be what is looked for.
const GREP: Options = &["-abcEFGHhIiLlnoPqrsTUuVvwxyZz -ABCDdefm= -R@
    --after-context= --basic-regexp --before-context= --binary --binary-files= --byte-offset --color? --colour? --context? --count
    --dereference-recursive@ --devices= --directories= --exclude-dir= --exclude-from= --exclude= --extended-regexp --file= --files-with-matches
    --files-without-match --fixed-strings --help --ignore-case --include= --initial-tab --invert-match --label= --line-buffered --line-number
    --line-regexp --max-count= --no-filename --no-ignore-case --no-messages --null --null-data --only-matching --perl-regexp --quiet --recursive
    --regexp= --silent --text --version --with-filename --word-regexp"];

const LS: Options = &["-1AaBbCcdFfGgHhiklmNnopQqRrSstUuvXxZ -ITw= -L@
    --all --almost-all --author --block-size= --classify? --color? --directory --escape --file-type --format= --full-time --group-directories-first
    --hide= --human-readable --ignore-backups --ignore= --inode --literal --no-group --numeric-uid-gid --quote-name --quoting-style= --recursive
    --reverse --si --size --sort= --time-style= --time= --width= --dereference@"];

const CAT: Options = &["-AbEensTtuv --number --number-nonblank --show-all --show-ends --show-nonprinting --show-tabs --squeeze-blank"];
const HEAD: Options = &["-qvz -cn= --bytes= --lines= --quiet --silent --verbose --zero-terminated"];
const TAIL: Options = &["-qrvz -cn= --bytes= --lines= --quiet --silent --verbose --zero-terminated"];
const WC: Options = &["-cLlmw --bytes --chars --lines --max-line-length --words"];
const WHICH: Options = &["-as --all"];
const TYPE: Options = &["-afPpt"];
const PWD: Options = &["-LPW"];

/// `-o` writes a file, and `-R` writes one in each folder.
const TREE: Options = &["-ACDFJNQSXacdfghinpqrstuvx -HILPT= -l@
    --charset= --device --dirsfirst --du --filelimit= --filesfirst --gitignore --ignore-case --inodes --matchdirs --noreport --prune --si --sort= --timefmt="];

/// `-o` writes a file, `-T` writes its own elsewhere, and `--compress-program` runs one.
const SORT: Options = &["-bCcdfghiMmnRrsuVz -kSt=
    --buffer-size= --check? --dictionary-order --field-separator= --general-numeric-sort --human-numeric-sort --ignore-case --ignore-leading-blanks
    --ignore-nonprinting --key= --merge --month-sort --numeric-sort --parallel= --random-sort --reverse --stable --unique --version-sort --zero-terminated"];

/// `/f` takes the names of the files to read from another file, which may name any.
const FINDSTR: Options = &["/beilmnoprsvx /acdg="];
const WHERE: Options = &["/fqrt"];
const DOS_TREE: Options = &["/af"];

/// What every command of PowerShell's own takes.
const COMMON: &str = "-Debug -Verbose -EA= -ErrorAction= -InfA= -InformationAction= -WA= -WarningAction=";
/// `-FollowSymlink` is left out, since it walks through links.
const GET_CHILD_ITEM: Options = &[COMMON, "-ad -af -ah -ar -as -Attributes= -Depth= -Directory -Exclude= -File -Filter= -Force -Hidden -Include= -LiteralPath= -LP= -Name -Path= -PSPath= -ReadOnly -Recurse -s -System"];
/// `-Wait` never ends.
const GET_CONTENT: Options = &[COMMON, "-Delimiter= -Encoding= -Exclude= -Filter= -First= -Force -Head= -Include= -Last= -LiteralPath= -LP= -Path= -PSPath= -Raw -ReadCount= -Tail= -TotalCount="];
const SELECT_STRING: Options = &[COMMON, "-AllMatches -CaseSensitive -Context= -Culture= -Encoding= -Exclude= -Include= -List -LiteralPath= -LP= -NoEmphasis -NotMatch -Path= -Pattern= -PSPath= -Quiet -Raw -SimpleMatch"];
const PATHS: Options = &[COMMON, "-Exclude= -Filter= -Force -Include= -IsValid -LiteralPath= -LP= -NewerThan= -OlderThan= -Path= -PathType= -PSPath= -Relative -Type="];
const GET_LOCATION: Options = &[COMMON];
const GET_COMMAND: Options = &[COMMON, "-All -CommandType= -ListImported -Module= -Name= -Noun= -ParameterName= -Syntax -TotalCount= -Type= -Verb="];
const SELECT_OBJECT: Options = &[COMMON, "-ExcludeProperty= -ExpandProperty= -First= -Index= -Last= -Property= -Skip= -SkipLast= -Unique"];
const SORT_OBJECT: Options = &[COMMON, "-Bottom= -CaseSensitive -Culture= -Descending -Property= -Stable -Top= -Unique"];
const MEASURE_OBJECT: Options = &[COMMON, "-AllStats -Average -Character -IgnoreWhiteSpace -Line -Maximum -Minimum -Property= -Sum -Word"];
const FORMAT: Options = &[COMMON, "-AutoSize -Expand= -Force -GroupBy= -HideTableHeaders -Property= -View= -Wrap"];
const OUT_STRING: Options = &[COMMON, "-NoNewline -Stream -Width="];
const GROUP_OBJECT: Options = &[COMMON, "-AsHashTable -AsString -CaseSensitive -Culture= -NoElement -Property="];

/// The program of this name, in small letters, if it only reads. Git goes by its subcommand instead ([`git_options`]).
fn reader(shell: Shell, program: &str) -> Option<Reader> {
    // PowerShell has commands of its own by these names on Windows, and the system's programs elsewhere.
    let own = shell == Shell::PowerShell && cfg!(windows);
    let (style, options, starts, shapes) = match program {
        "rg" => (Style::Dashes, RG, true, true),
        "grep" => (Style::Dashes, GREP, true, true),
        "head" => (Style::Dashes, HEAD, true, true),
        "tail" => (Style::Dashes, TAIL, true, true),
        "wc" => (Style::Dashes, WC, true, true),
        "which" => (Style::Dashes, WHICH, true, false),
        "findstr" => (Style::Slashes, FINDSTR, true, true),
        "where.exe" => (Style::Slashes, WHERE, true, false),
        "ls" if !own => (Style::Dashes, LS, true, false),
        "cat" if !own => (Style::Dashes, CAT, true, false),
        "tree" if !own => (Style::Dashes, TREE, true, false),
        "tree" => (Style::Slashes, DOS_TREE, true, false),
        "sort" if !own => (Style::Dashes, SORT, false, true),
        "dir" if shell == Shell::Bash => (Style::Dashes, LS, true, false),
        "type" if shell == Shell::Bash => (Style::Dashes, TYPE, true, false),
        "pwd" if shell == Shell::Bash => (Style::Dashes, PWD, true, false),
        _ if shell == Shell::Bash => return None,
        "get-childitem" | "gci" | "ls" | "dir" => (Style::Named, GET_CHILD_ITEM, true, false),
        "get-content" | "gc" | "cat" | "type" => (Style::Named, GET_CONTENT, true, false),
        "select-string" | "sls" => (Style::Named, SELECT_STRING, true, true),
        "test-path" | "get-item" | "gi" | "resolve-path" => (Style::Named, PATHS, true, false),
        "get-location" | "pwd" => (Style::Named, GET_LOCATION, true, false),
        "get-command" | "gcm" => (Style::Named, GET_COMMAND, true, false),
        "select-object" | "select" => (Style::Named, SELECT_OBJECT, false, true),
        "sort-object" | "sort" => (Style::Named, SORT_OBJECT, false, true),
        "measure-object" | "measure" => (Style::Named, MEASURE_OBJECT, false, true),
        "format-table" | "ft" | "format-list" | "fl" => (Style::Named, FORMAT, false, true),
        "out-string" => (Style::Named, OUT_STRING, false, true),
        "group-object" => (Style::Named, GROUP_OBJECT, false, true),
        _ => return None,
    };
    Some(Reader { style, options, starts, shapes, searches: matches!(program, "rg" | "grep" | "findstr" | "select-string" | "sls") })
}

/// How a difference is shown. `--output` writes a file, and `--ext-diff` and `--textconv` run a program.
const DIFFERENCE: &str = "-abcmpRrstuWwz -GSU= -BCMX?
    --abbrev? --anchored= --binary --cached --cc --check --color-moved-ws= --color-moved? --color-words? --color? --combined-all-paths --compact-summary
    --cumulative --default-prefix --diff-algorithm= --diff-filter= --diff-merges= --dirstat? --dst-prefix= --exit-code --find-copies-harder --find-copies?
    --find-renames? --full-index --function-context --histogram --ignore-all-space --ignore-blank-lines --ignore-cr-at-eol --ignore-matching-lines=
    --ignore-space-at-eol --ignore-space-change --ignore-submodules? --indent-heuristic --inter-hunk-context= --irreversible-delete --merge-base --minimal
    --name-only --name-status --no-abbrev --no-color --no-color-moved --no-diff-merges --no-ext-diff --no-indent-heuristic --no-index --no-patch --no-prefix
    --no-relative --no-rename-empty --no-renames --no-textconv --numstat --patch --patch-with-raw --patch-with-stat --patience --pickaxe-all --pickaxe-regex
    --quiet --raw --relative? --remerge-diff --rename-empty --rotate-to= --shortstat --skip-to= --src-prefix= --staged --stat-count= --stat-graph-width=
    --stat-name-width= --stat-width= --stat? --submodule? --summary --text --unified= --word-diff-regex= --word-diff? --ws-error-highlight=";

/// Which commits, and how each is shown.
const COMMITS: &str = "-EFgiP -Ln=
    --abbrev-commit --after= --all --all-match --ancestry-path --author-date-order --author= --basic-regexp --before= --boundary --branches? --cherry
    --cherry-mark --cherry-pick --children --committer= --date-order --date= --decorate-refs-exclude= --decorate-refs= --decorate? --dense --encoding=
    --exclude= --extended-regexp --first-parent --fixed-strings --follow --format= --full-diff --full-history --glob= --graph --grep= --invert-grep --left-only
    --left-right --log-size --mailmap --max-count= --max-parents= --merges --min-parents= --no-abbrev-commit --no-decorate --no-graph --no-mailmap
    --no-max-parents --no-merges --no-min-parents --no-notes --no-walk? --not --notes? --oneline --parents --perl-regexp --pretty? --reflog
    --regexp-ignore-case --relative-date --remotes? --reverse --right-only --show-notes --show-pulls --simplify-by-decoration --simplify-merges --since=
    --skip= --source --sparse --tags? --topo-order --until= --use-mailmap --walk-reflogs";

/// Which branches or tags a list has, and how it looks.
const LISTED: &str = "-i --abbrev? --color? --column? --contains= --format= --ignore-case --list --merged= --no-color --no-column --no-contains= --no-merged= --points-at= --sort=";

/// The options one of git's subcommands only reads with, if it is one that reads. `branch`, `tag` and `remote` only list.
fn git_options(subcommand: &str) -> Option<Options> {
    let options: Options = match subcommand {
        "status" => &["-bsvz -u? --ahead-behind --branch --column? --find-renames? --ignore-submodules? --ignored? --long --no-ahead-behind --no-column --no-renames
            --porcelain? --renames --short --show-stash --untracked-files? --verbose"],
        "diff" => &[DIFFERENCE],
        "log" | "show" => &[DIFFERENCE, COMMITS],
        "shortlog" => &["-cens -w? --after= --all --author= --before= --branches? --committer --email --format= --group= --no-merges --numbered --since= --summary --until="],
        "blame" => &["-bceflnpstw -L= -CM? --abbrev= --color-by-age --color-lines --contents= --date= --encoding= --first-parent --ignore-rev= --ignore-revs-file= --incremental
            --line-porcelain --minimal --no-progress --porcelain --progress --reverse --root --score-debug --show-email --show-name --show-number --show-stats --since="],
        // `-O` and `--open-files-in-pager` run a program.
        "grep" => &["-acEFGHhIiLlnoPpqrvWwz -ABCefm=
            --after-context= --all-match --and --basic-regexp --before-context= --break --cached --color? --column --context= --count --exclude-standard --extended-regexp
            --files-with-matches --files-without-match --fixed-strings --full-name --function-context --heading --ignore-case --invert-match --line-number --max-count=
            --max-depth= --name-only --no-color --no-exclude-standard --no-index --no-recursive --no-textconv --not --null --only-matching --or --perl-regexp --quiet
            --recurse-submodules --recursive --show-function --text --threads= --untracked --word-regexp"],
        "ls-files" => &["-cdikmostuvz -Xx= --abbrev? --cached --deduplicate --deleted --directory --eol --error-unmatch --exclude-from= --exclude-per-directory= --exclude-standard
            --exclude= --format= --full-name --ignored --killed --modified --no-empty-directory --others --recurse-submodules --stage --unmerged --with-tree="],
        "rev-parse" => &["-q --abbrev-ref? --absolute-git-dir --all --branches? --default= --flags --git-common-dir --git-dir --git-path= --glob= --is-bare-repository
            --is-inside-git-dir --is-inside-work-tree --is-shallow-repository --no-flags --no-revs --not --path-format= --quiet --remotes? --revs-only --short?
            --show-cdup --show-object-format? --show-prefix --show-superproject-working-tree --show-toplevel --since= --symbolic --symbolic-full-name --tags? --until= --verify"],
        "describe" => &["--abbrev? --all --always --broken? --candidates= --contains --debug --dirty? --exact-match --exclude= --first-parent --long --match= --tags"],
        "branch" => &["-arv --all --no-abbrev --remotes --show-current --verbose", LISTED],
        "tag" => &["-l -n?", LISTED],
        "remote" => &["-v --verbose"],
        _ => return None,
    };
    Some(options)
}

/// The options that say what a program looks for, or that it looks for nothing, so its first word is a path.
const GIVES_PATTERN: [&str; 9] = ["-e", "--regexp", "-f", "--file", "--files", "--type-list", "-pattern", "/c", "/g"];
/// The options whose value is what to look for, never a path.
const SEARCHED: [&str; 7] = ["-e", "--regexp", "-S", "-G", "--grep", "-pattern", "/c"];
/// Git's options whose value is never a path: how a commit is shown, when it was made and by whom.
const NO_PATH: [&str; 9] = ["--format", "--pretty", "--since", "--until", "--after", "--before", "--date", "--author", "--committer"];
/// What a shell may put file names in place of, outside quotes. The last three are zsh's, where it is set to.
const WILDCARDS: [char; 6] = ['*', '?', '[', '^', '~', '#'];

/// Every entry of a list, with what it takes.
fn entries(options: Options) -> impl Iterator<Item = (&'static str, Takes)> {
    options.iter().flat_map(|group| group.split_whitespace()).map(|entry| {
        let takes = match entry.chars().last() {
            Some('=') => Takes::Value,
            Some('?') => Takes::Maybe,
            Some('@') => Takes::Links,
            _ => return (entry, Takes::Nothing),
        };
        (&entry[..entry.len() - 1], takes)
    })
}

/// What an option that is spelled out takes, if it is listed: `--glob`, or `-Path` in any case.
fn whole(options: Options, name: &str, any_case: bool) -> Option<Takes> {
    entries(options).find(|(entry, _)| if any_case { entry.eq_ignore_ascii_case(name) } else { entry.starts_with("--") && *entry == name }).map(|(_, takes)| takes)
}

/// What an option of one letter takes, if it is listed after this mark, `-` or `/`.
fn letter_takes(options: Options, mark: char, letter: char) -> Option<Takes> {
    entries(options).find(|(entry, _)| !entry.starts_with("--") && entry.strip_prefix(mark).is_some_and(|letters| letters.contains(letter))).map(|(_, takes)| takes)
}

// ---------------------------------------------------------------------------
// A program's words as the program takes them
// ---------------------------------------------------------------------------

/// What a program's words come to, once every option is found on its list.
#[derive(Default)]
struct Taken<'a> {
    /// The options given, by name, a letter of a bundle too. A named one is in small letters.
    options: Vec<String>,
    said: Vec<Said<'a>>,
    /// An option walks through links.
    links: bool,
}

/// A word, or a part of one, that is no option's name.
struct Said<'a> {
    /// The option whose value it is.
    option: Option<String>,
    /// Which of the program's own arguments it belongs to, from 0, where it is no option's value.
    argument: Option<usize>,
    text: &'a str,
    /// Its word stood in quotes.
    quoted: bool,
}

impl<'a> Taken<'a> {
    fn add(&mut self, option: Option<String>, text: &'a str, quoted: bool) {
        let argument = option.is_none().then(|| self.said.iter().filter_map(|said| said.argument).max().map_or(0, |last| last + 1));
        self.said.push(Said { option, argument, text, quoted });
    }

    /// Adds a word to the list the last one started.
    fn join(&mut self, text: &'a str, quoted: bool) {
        let (option, argument) = self.said.last().map_or((None, Some(0)), |last| (last.option.clone(), last.argument));
        self.said.push(Said { option, argument, text, quoted });
    }
}

/// Whether a word is a dash and a number, as in `git log -5`, which no program here writes or runs anything for.
fn number(text: &str) -> bool {
    text.strip_prefix('-').is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|digit| digit.is_ascii_digit()))
}

fn is_option(text: &str) -> bool {
    text.starts_with('-') && text != "-" && !number(text)
}

/// Reads options such as `-rn`, `-A5` and `--glob=x`. `None` where one isn't listed or isn't written as listed.
/// `after` says whether a word after `--` may start with a dash, which only programs that surely end their options
/// there may have.
fn dashed<'a>(words: &'a [Word], options: Options, after: bool) -> Option<Taken<'a>> {
    let mut taken = Taken::default();
    let mut words = words.iter();
    while let Some(word) = words.next() {
        let text = word.text.as_str();
        if number(text) {
            continue;
        }
        if !is_option(text) {
            taken.add(None, text, word.quoted);
            continue;
        }
        if text == "--" {
            for word in words.by_ref() {
                if is_option(&word.text) && !after {
                    return None;
                }
                taken.add(None, &word.text, word.quoted);
            }
            break;
        }
        let mut valued = None;
        if text.starts_with("--") {
            let (name, value) = text.split_once('=').map_or((text, None), |(name, value)| (name, Some(value)));
            valued = Some((name.to_string(), whole(options, name, false)?, value));
        } else {
            for (at, letter) in text.char_indices().skip(1) {
                let (name, takes) = (format!("-{letter}"), letter_takes(options, '-', letter)?);
                if matches!(takes, Takes::Value | Takes::Maybe) {
                    let rest = &text[at + letter.len_utf8()..];
                    valued = Some((name, takes, (!rest.is_empty()).then_some(rest)));
                    break;
                }
                taken.links |= takes == Takes::Links;
                taken.options.push(name);
            }
        }
        let Some((name, takes, value)) = valued else { continue };
        taken.options.push(name.clone());
        match (takes, value) {
            (Takes::Nothing | Takes::Maybe, None) => {}
            (Takes::Links, None) => taken.links = true,
            (Takes::Nothing | Takes::Links, Some(_)) => return None,
            (Takes::Value | Takes::Maybe, Some(value)) => {
                // Some programs take the `=` of `-f=x` for part of the value, and some don't.
                if let Some(value) = value.strip_prefix('=') {
                    taken.add(Some(name.clone()), value, word.quoted);
                }
                taken.add(Some(name), value, word.quoted);
            }
            (Takes::Value, None) => {
                if let Some(next) = words.next() {
                    if is_option(&next.text) {
                        return None;
                    }
                    taken.add(Some(name), &next.text, next.quoted);
                }
            }
        }
    }
    Some(taken)
}

/// Reads options such as `/s`, `/sn` and `/c:x`, with a dash too, and with the second slash Git Bash needs.
fn slashed<'a>(words: &'a [Word], options: Options) -> Option<Taken<'a>> {
    let mut taken = Taken::default();
    for word in words {
        let text = word.text.as_str();
        let option = text.strip_prefix("//").or_else(|| text.strip_prefix(['/', '-'])).filter(|option| !option.is_empty());
        let Some(option) = option else {
            taken.add(None, text, word.quoted);
            continue;
        };
        let (letters, value) = option.split_once(':').map_or((option, None), |(letters, value)| (letters, Some(value)));
        let letters = letters.to_ascii_lowercase();
        let mut letters = letters.chars().rev();
        if let Some(value) = value {
            let letter = letters.next()?;
            if letter_takes(options, '/', letter)? != Takes::Value {
                return None;
            }
            taken.options.push(format!("/{letter}"));
            taken.add(Some(format!("/{letter}")), value, word.quoted);
        }
        for letter in letters {
            if letter_takes(options, '/', letter)? != Takes::Nothing {
                return None;
            }
            taken.options.push(format!("/{letter}"));
        }
    }
    Some(taken)
}

/// Reads the options of PowerShell's own commands. One in quotes is a value there, never an option.
fn named<'a>(words: &'a [Word], options: Options) -> Option<Taken<'a>> {
    let mut taken = Taken::default();
    let mut waiting = None;
    for word in words {
        let text = word.text.as_str();
        if word.joined {
            taken.join(text, word.quoted);
            continue;
        }
        if word.quoted || !is_option(text) {
            taken.add(waiting.take(), text, word.quoted);
            continue;
        }
        let (name, value) = text.split_once(':').map_or((text, None), |(name, value)| (name, Some(value)));
        let takes = whole(options, name, true)?;
        let name = name.to_ascii_lowercase();
        taken.options.push(name.clone());
        waiting = None;
        match (takes, value) {
            (Takes::Nothing, None) => {}
            (Takes::Value, None | Some("")) => waiting = Some(name),
            (Takes::Value, Some(value)) => taken.add(Some(name), value, word.quoted),
            _ => return None,
        }
    }
    Some(taken)
}

/// Whether one program of a pipe, with its words, only reads, and only where it may.
fn program_reads(words: &[Word], first: bool, place: &Place) -> Result<(), Refused> {
    let Some((program, mut words)) = words.split_first().filter(|(program, _)| !program.quoted) else { return Err(Refused::Unclear) };
    let name = program.text.to_ascii_lowercase();
    let git = name == "git";
    let mut subcommand = "";
    let reader = if git {
        // Any other option before the subcommand can set what git runs, such as its pager.
        let paged = words.iter().take_while(|word| word.text == "--no-pager").count();
        let Some((sub, rest)) = words[paged..].split_first().filter(|(sub, _)| !sub.text.starts_with('-')) else { return Err(Refused::Unclear) };
        (subcommand, words) = (sub.text.as_str(), rest);
        let options = git_options(subcommand).ok_or(Refused::Changes)?;
        Reader { style: Style::Dashes, options, starts: true, shapes: false, searches: subcommand == "grep" }
    } else {
        reader(place.shell, &name).ok_or(Refused::Changes)?
    };
    let powershell = place.shell == Shell::PowerShell;
    let own = reader.style == Style::Named;
    if !(if first { reader.starts } else { reader.shapes }) || powershell && !own && words.iter().any(passed_on_otherwise) {
        return Err(Refused::Unclear);
    }
    // Started from PowerShell, Git's Unix programs put names in place of a wildcard and part a word at a `'` themselves,
    // also in one that stood in quotes. These three were measured to take it as it is.
    let as_given = !powershell || own || matches!(name.as_str(), "rg" | "git" | "findstr");
    // What such a program parts a word into may be a path, which this rule would never see.
    if !as_given && words.iter().any(|word| word.text.contains('\'')) {
        return Err(Refused::Unclear);
    }

    let taken = match reader.style {
        Style::Dashes => dashed(words, reader.options, matches!(name.as_str(), "rg" | "grep")),
        Style::Slashes => slashed(words, reader.options),
        Style::Named => named(words, reader.options),
    };
    // These make, move and remove what they are given a name for, so anything but listing is a change.
    let lists = matches!(subcommand, "branch" | "tag" | "remote");
    let Some(taken) = taken else { return Err(if lists { Refused::Changes } else { Refused::Unclear }) };
    let has = |options: &[&str]| taken.options.iter().any(|option| options.contains(&option.as_str()));
    let own_arguments = taken.said.iter().any(|said| said.argument.is_some());
    if lists && own_arguments && !has(&["--list"]) && !(subcommand == "tag" && has(&["-l"])) {
        return Err(Refused::Changes);
    }
    // It sorts what comes down the pipe. Windows' own takes `/o` for a file to write.
    if name == "sort" && !own && own_arguments {
        return Err(Refused::Unclear);
    }
    // A shell puts the names it finds in place of a wildcard, and one that starts with a dash would be an option.
    let expands = |word: &Word| (powershell || !word.quoted) && word.text.contains(['*', '?', '[']) && word.text.starts_with(['*', '?', '[', '-']);
    if !own && words.iter().any(expands) && has_name_with_dash(place.folder) {
        return Err(Refused::Unclear);
    }

    let pattern_given = has(&GIVES_PATTERN);
    for said in &taken.said {
        let no_path = match said.option.as_deref() {
            Some(option) => SEARCHED.contains(&option) || git && NO_PATH.contains(&option),
            None => reader.searches && !pattern_given && said.argument == Some(0),
        };
        // Of the names a shell puts in place of a wildcard, the second would be a path.
        let no_path = no_path && (said.quoted || !said.text.contains(WILDCARDS));
        if cfg!(windows) && !no_path && another_computers(said.text, place.folder) {
            return Err(Refused::Outside);
        }
        if !place.held || no_path && as_given {
            continue;
        }
        let path = match said.option.as_deref() {
            // `git log -L1,20:src/cart.ts` names its file after the lines.
            Some("-L") if git => said.text.rsplit(':').next().unwrap_or_default(),
            // `git show HEAD:src/cart.ts` names it after the revision.
            None if subcommand == "show" && !path_inside(place.folder, said.text) => said.text.split_once(':').map_or(said.text, |(_, path)| path),
            _ => said.text,
        };
        let path = if powershell { path.replace('\\', "/") } else { path.to_string() };
        // `.?` and `.*` may stand for `..`.
        if path.split(['/', '\\']).any(|part| part.starts_with('.') && part.contains(['*', '?', '['])) {
            return Err(Refused::Unclear);
        }
        if !path_inside(place.folder, &path) || !resolves_inside(place.folder, Path::new(place.folder), &path, Marks::Shell) {
            return Err(Refused::Outside);
        }
    }
    if place.held && taken.links {
        return Err(Refused::Outside);
    }
    Ok(())
}

fn has_name_with_dash(folder: &str) -> bool {
    std::fs::read_dir(folder).is_ok_and(|entries| entries.flatten().any(|entry| entry.file_name().to_string_lossy().starts_with('-')))
}

// ---------------------------------------------------------------------------
// Paths
// ---------------------------------------------------------------------------

/// `text` read as an address is, with `%20` and the like as what they stand for.
pub(crate) fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = |offset: usize| bytes.get(at + offset).and_then(|byte| (*byte as char).to_digit(16));
        match (bytes[at], hex(1), hex(2)) {
            (b'%', Some(high), Some(low)) => {
                decoded.push((high * 16 + low) as u8);
                at += 3;
            }
            (byte, _, _) => {
                decoded.push(byte);
                at += 1;
            }
        }
    }
    String::from_utf8(decoded).unwrap_or_else(|_| text.to_string())
}

/// Decodes a `file://` URI into a local filesystem path when present. One that names a computer becomes its `//` path.
pub(crate) fn strip_file_uri(path: &str) -> String {
    let Some(rest) = path.strip_prefix("file://") else { return path.to_string() };
    let text = percent_decoded(rest);
    let text = text.strip_prefix("localhost/").map(|rest| format!("/{rest}")).unwrap_or(text);
    let drive = |text: &str| text.len() >= 2 && text.as_bytes()[1] == b':' && text.as_bytes()[0].is_ascii_alphabetic();
    match text.strip_prefix('/') {
        Some(rest) if drive(rest) => rest.to_string(),
        None if !drive(&text) => format!("//{text}"),
        _ => text,
    }
}

/// A path to compare with another: forward slashes, no `\\?\` in front, and small letters on Windows.
fn tidy(path: &str) -> String {
    let path = strip_file_uri(path.trim()).replace('\\', "/");
    let device = ["//?/", "//./", "/??/"].iter().find_map(|device| path.strip_prefix(device));
    let path = match device {
        Some(rest) if rest.get(..4).is_some_and(|start| start.eq_ignore_ascii_case("unc/")) => format!("//{}", &rest[4..]),
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest.to_string(),
        _ => path,
    };
    if cfg!(windows) { path.to_lowercase() } else { path }
}

/// Whether a path names the folder or something in it. A relative one is the folder's own, unless it climbs
/// out with `..` or starts from a home folder with `~`.
pub(crate) fn path_inside(folder: &str, raw: &str) -> bool {
    let (path, folder) = (tidy(raw), tidy(folder));
    let (path, folder) = (path.trim_end_matches('/'), folder.trim_end_matches('/'));
    // Windows takes dots and spaces off the end of a name, so `.. ` climbs too.
    let climbs = |part: &str| part.matches('.').count() >= 2 && part.chars().all(|letter| matches!(letter, '.' | ' '));
    if path.split('/').any(climbs) || path.starts_with('~') {
        return false;
    }
    let inside = path == folder || path.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/'));
    // A relative path is the folder's own (traversal was rejected above).
    inside || !(path.starts_with('/') || path.contains(':'))
}

/// Whether a path is in another computer's folder, which Windows signs in to by itself as it is opened, giving that
/// computer the account's login answer. The share the project itself lies on is none.
pub(crate) fn another_computers(raw: &str, folder: &str) -> bool {
    let share = |path: &str| {
        let path = tidy(path);
        let mut parts = path.strip_prefix("//")?.trim_start_matches('/').split('/');
        let computer = parts.next().filter(|computer| !computer.is_empty())?.to_string();
        Some((computer, parts.next().unwrap_or_default().to_string()))
    };
    // PowerShell also takes a path after what serves it, as in `FileSystem::\\computer\share`.
    raw.split("::").filter_map(share).any(|named| share(folder) != Some(named))
}

/// What a wildcard in a path means.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Marks {
    /// Nothing: a folder may be called `[old]`.
    Names,
    /// A shell puts in its place whatever it matches, a link too, and `**` is no different from `*`.
    Shell,
    /// It says which files a search shows. The search walks on from a `**` by itself, and follows no links there.
    Search,
}

/// How many files and folders are looked at for one path with wildcards before it counts as not to be followed.
const LOOKED_AT: usize = 50_000;

/// Whether everything a path may name, from the folder `from`, is still inside the project's folder once the links on
/// the way are followed, so a link in the project that points elsewhere is no way out of it. A path that is not there
/// is followed up to the last folder that is. Anything that cannot be followed is not inside.
///
/// Ask [`path_inside`] first: a path on another computer would be opened here.
pub(crate) fn resolves_inside(folder: &str, from: &Path, raw: &str, marks: Marks) -> bool {
    let Ok(root) = std::fs::canonicalize(folder) else { return false };
    let raw = strip_file_uri(raw.trim());
    if marks == Marks::Names {
        return follows_inside(&root, &from.join(raw));
    }
    let same = |one: &Component, other: &Component| {
        let (one, other) = (one.as_os_str(), other.as_os_str());
        if cfg!(windows) { one.eq_ignore_ascii_case(other) } else { one == other }
    };
    // A whole path in the folder goes on from the folder, so that a mark in the folder's own name is no wildcard.
    let own: Vec<Component> = Path::new(folder).components().collect();
    let parts: Vec<Component> = Path::new(&raw).components().collect();
    let whole = parts.len() >= own.len() && own.iter().zip(&parts).all(|(own, part)| same(own, part));
    let (from, parts) = if whole { (Path::new(folder), &parts[own.len()..]) } else { (from, &parts[..]) };

    let wild = |part: &Component| matches!(part, Component::Normal(name) if name.to_string_lossy().contains(['*', '?', '[', '{', '\\']));
    let plain = parts.iter().position(wild).unwrap_or(parts.len());
    let mut start = from.to_path_buf();
    start.extend(&parts[..plain]);
    if !follows_inside(&root, &start) {
        return false;
    }
    // From the first wildcard on, every folder it may stand for is gone through, and every link it matches followed.
    let mut places: Vec<PathBuf> = vec![start];
    let mut left = LOOKED_AT;
    // A `{` closed only in a later part, as in `{a/b,c}`, says nothing of how deep the parts after it lie.
    let mut open = false;
    for part in &parts[plain..] {
        let name = part.as_os_str().to_string_lossy();
        if marks == Marks::Search && name == "**" {
            return true;
        }
        if name == ".." {
            return false;
        }
        open |= name.matches('{').count() != name.matches('}').count();
        let mut next = Vec::new();
        for place in &places {
            left = left.saturating_sub(1);
            if !open && !wild(part) {
                let there = place.join(part);
                if left == 0 || !follows_inside(&root, &there) {
                    return false;
                }
                if there.is_dir() {
                    next.push(there);
                }
                continue;
            }
            // What is no folder, or can't be listed, has nothing a wildcard could stand for.
            let Ok(entries) = std::fs::read_dir(place) else { continue };
            for entry in entries {
                left = left.saturating_sub(1);
                let Ok(entry) = entry else { return false };
                if left == 0 {
                    return false;
                }
                if !open && !may_name(&name, &entry.file_name().to_string_lossy()) {
                    continue;
                }
                let Ok(kind) = entry.file_type() else { return false };
                if kind.is_symlink() && !follows_inside(&root, &entry.path()) {
                    return false;
                }
                if kind.is_symlink() || kind.is_dir() {
                    next.push(entry.path());
                }
            }
        }
        places = next;
    }
    true
}

/// Whether a path, or the last folder on it that is there, is inside `root` once its links are followed.
fn follows_inside(root: &Path, path: &Path) -> bool {
    let mut there = path;
    loop {
        match std::fs::canonicalize(there) {
            Ok(real) => return real.starts_with(root),
            // A word that can't be a file's name, such as a search for `a|b`, isn't there either.
            Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory | ErrorKind::InvalidFilename) => {
                match there.parent().filter(|parent| !parent.as_os_str().is_empty()) {
                    Some(parent) => there = parent,
                    None => return false,
                }
            }
            Err(_) => return false,
        }
    }
}

/// Whether a part of a path with wildcards may stand for this name: rather too often than too seldom, in any case,
/// and from a `[`, a `{` or a backslash on for anything.
fn may_name(part: &str, name: &str) -> bool {
    let letters = |text: &str| text.to_lowercase().chars().collect::<Vec<char>>();
    let (part, name) = (letters(part), letters(name));
    if part == name {
        return true;
    }
    let (mut at, mut read) = (0, 0);
    // Past the last `*`, and how much of the name that one took.
    let mut star: Option<(usize, usize)> = None;
    loop {
        match part.get(at) {
            Some('[' | '{' | '\\') => return true,
            Some('*') => {
                at += 1;
                star = Some((at, read));
                continue;
            }
            Some(letter) if name.get(read).is_some_and(|found| *letter == '?' || letter == found) => {
                (at, read) = (at + 1, read + 1);
                continue;
            }
            None if read == name.len() => return true,
            _ => {}
        }
        match star {
            Some((past, taken)) if taken < name.len() => {
                star = Some((past, taken + 1));
                (at, read) = (past, taken + 1);
            }
            _ => return false,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use Refused::{Changes, Outside, Unclear};
    use Shell::{Bash, PowerShell};

    const SHOP: &str = if cfg!(windows) { r"D:\Shop" } else { "/shop" };

    fn free(shell: Shell, command: &str) -> Option<Refused> {
        refused(command, &Place { shell, folder: SHOP, held: false })
    }

    /// Everyday commands of planning. A line added here must pass.
    #[test]
    fn everyday_reading_goes_ahead() {
        for command in [
            "git status",
            "git status -sb",
            "git --no-pager log --oneline -20",
            "git log --oneline -5",
            "git log --graph --all --decorate",
            "git log --stat --since=2.weeks -- src",
            "git log -p -S coupon src/cart.ts",
            "git log \"--format=%h %an %s\" -n 10",
            "git log --format=\"%h %s\" -10",
            "rg --glob='*.ts' coupon src",
            "git log --since \"2 weeks ago\" --author=Robin --no-merges",
            "git log -L10,20:src/cart.ts",
            "git diff HEAD~1 -- src/cart.ts",
            "git diff --stat main...dev",
            "git diff --cached --name-only",
            "git diff -U10 -w -M90%",
            "git show HEAD:README.md",
            "git show --stat HEAD",
            "git blame -L 10,20 src/cart.ts",
            "git grep -n \"coupon|voucher\"",
            "git ls-files src",
            "git rev-parse --abbrev-ref HEAD",
            "git describe --tags --always",
            "git shortlog -sn",
            "git branch -a",
            "git branch -vv",
            "git branch --list \"feature/*\"",
            "git branch --contains HEAD",
            "git tag -l",
            "git tag --sort=-creatordate",
            "git remote -v",
            "rg -n coupon src",
            "rg \"a|b\" src",
            "rg -i -tts -C3 'apply coupon' src",
            "rg -n --glob \"*.ts\" -g !dist coupon",
            "rg --files src",
            "rg -uul coupon",
            "rg -o --no-filename \"coupon-[0-9]+\"",
            "rg \"// TODO\" src",
            "rg \"\\bcoupon\\b\" src",
            "rg -- \"--pre\" src",
            "grep -rn coupon src",
            "grep -rnE \"coupon|voucher\" --include=*.ts src",
            "grep -A 3 -B3 coupon src/cart.ts",
            "ls",
            "ls -la src",
            "cat README.md | head -20",
            "cat -n src/cart.ts | tail -n +20",
            "head -n -5 README.md",
            "wc -l README.md src/*.ts",
            "cat a.txt | sort -u | wc -l",
            "cat a.txt | sort -k2 -t, -rn",
            "tree -L 2 -I node_modules",
            "which git",
            "pwd",
        ] {
            assert_eq!(free(Bash, command), None, "{command}");
        }
        for command in [
            "Get-ChildItem -Force",
            "Get-ChildItem -Recurse -Name | Select-Object -First 50",
            "Get-ChildItem -Recurse -File | Measure-Object",
            "Get-ChildItem src -Recurse -Include *.ts, *.json",
            "Get-ChildItem -Path \"src\" -Filter \"*.ts\" -Depth 2",
            "gci src -ErrorAction SilentlyContinue",
            "Get-ChildItem | Sort-Object Length -Descending | Format-Table Name,Length -AutoSize",
            "Get-Content \"src\\cart.ts\" | Select-String coupon",
            "Get-Content src\\cart.ts -TotalCount 40",
            "Get-Content -Raw README.md",
            "get-content -path:README.md -tail 20",
            "git log --format=\"%h %s\" -10",
            "Select-String -Path src\\*.ts -Pattern \"a|b\" -Context 2,3",
            "Get-ChildItem -Recurse | Select-String \"// TODO\" -List | Select-Object Path, LineNumber",
            "Test-Path package.json",
            "Get-Command git",
            "git status",
            "git log --oneline -5",
            "git diff HEAD~1 -- src\\cart.ts",
            "git branch -a",
            "rg \"a|b\" src",
            "rg -n coupon src\\cart.ts",
            "rg \"don't\" src",
            "Select-String \"don't\" src/app.js",
            "rg --files | Select-Object -First 20",
            "findstr /s /n coupon *.ts",
            "findstr \"/c:apply coupon\" src\\cart.ts",
            "where.exe git",
        ] {
            assert_eq!(free(PowerShell, command), None, "{command}");
        }
    }

    /// Everything the security reviews of December 2026 got past the rule, and what it refused before, each with what
    /// the agent is told. A line added here must be refused.
    #[test]
    fn what_may_write_or_run_something_is_refused_however_it_is_written() {
        for (command, why) in [
            // Options in quotes, in a bundle or written short.
            ("rg \"--pre=tool\" foo", Unclear),
            ("ls | sort \"--compress-program=tool\"", Unclear),
            ("ls | sort \"-o\" out.txt", Unclear),
            ("sort \"-o\" out.txt", Unclear),
            ("tree \"-o\" out.txt", Unclear),
            ("git diff \"--output=out.txt\"", Unclear),
            ("git diff \"--ext-diff\"", Unclear),
            ("git grep \"--open-files-in-pager=tool\" foo", Unclear),
            ("ls | sort -uo out.txt", Unclear),
            ("tree -ao out.txt", Unclear),
            ("ls | sort -S 1 --compress=tool", Unclear),
            ("ls | sort --out=out.txt", Unclear),
            ("git diff --outpu=out.txt", Unclear),
            ("git branch --unset-upstream", Changes),
            // A value that looks like an option, or an end of the options that is none.
            ("rg -e --pre=tool foo", Unclear),
            ("rg -e -- --pre=tool foo", Unclear),
            ("tree -LP 2 -- -o out.txt", Unclear),
            ("tree -R -L 1", Unclear),
            // What the shell would put together itself.
            ("cat .'.'/notes.txt", Unclear),
            ("cat \"a\"b", Unclear),
            ("cat a\\ b", Unclear),
            ("rg \"open", Unclear),
            ("git log --format=\"%h\"x", Unclear),
            ("git log --pretty=format:\"%h %s\"", Unclear),
            ("git diff --output=\"x\"", Unclear),
            // Redirection, chaining and the like, which the rule refused before too.
            ("rg coupon 2>/dev/null", Unclear),
            ("rg coupon src 2>&1 | head -5", Unclear),
            ("cd src && git log", Unclear),
            ("cat $HOME/notes.txt", Unclear),
            ("cat `ls`", Unclear),
            ("rg --pre ./run.sh coupon", Unclear),
            ("rg --hostname-bin ./run.sh x", Unclear),
            ("cat a.txt | sort -o a.txt", Unclear),
            ("git -c core.pager=evil log", Unclear),
            ("git status && rm -rf .", Changes),
            ("echo hi > notes.txt", Changes),
            ("npm install", Changes),
            ("git commit -m x", Changes),
            ("git checkout main", Changes),
            ("git branch -D old", Changes),
            ("git branch new-feature", Changes),
            ("git branch -a new-feature", Changes),
            ("git tag v1", Changes),
            ("git remote add other url", Changes),
            ("ls | xargs rm", Changes),
            ("", Changes),
        ] {
            assert_eq!(free(Bash, command), Some(why), "{command}");
        }
        for (command, why) in [
            ("rg \"--pre=tool\" foo", Unclear),
            ("git diff \"--output=out.txt\"", Unclear),
            ("git diff --outpu=out.txt", Unclear),
            ("Get-ChildItem -Rec", Unclear),
            ("Get-ChildItem –Recurse", Unclear),
            ("git log --format=\"%h\"x", Unclear),
            ("git diff --output=\"x\"", Unclear),
            // Windows PowerShell hands these on as other words.
            ("rg -e \"\" -- --pre=tool", Unclear),
            ("rg 'a\" --pre=tool \"b' src", Unclear),
            ("rg foo \"a b\\\" \"x --pre=tool y\"", Unclear),
            ("rg foo a, --pre=tool", Unclear),
            ("rg foo -- --% --pre=tool", Unclear),
            ("rg -g*.ts foo", Unclear),
            // Git's Unix programs part a word at the single quote.
            ("grep \"x' '//host/share/x\" README.md", Unclear),
            // A file's lines would be the paths to read.
            ("Get-Content list.txt | Get-Content", Unclear),
            ("Get-ChildItem; Get-Location", Unclear),
            ("Get-Content $env:USERPROFILE\\secret", Unclear),
            ("Remove-Item -Recurse dist", Changes),
            ("Get-ChildItem | Remove-Item", Changes),
            ("Get-ChildItem; Remove-Item x", Changes),
            ("Get-ChildItem | ForEach-Object { Remove-Item $_ }", Changes),
            ("(Get-Item x).Delete()", Changes),
            ("& ./script.ps1", Changes),
        ] {
            assert_eq!(free(PowerShell, command), Some(why), "{command}");
        }
        // Another computer's folder, which Windows signs in to, is refused on every project but one that lies there.
        #[cfg(windows)]
        for (shell, command) in [
            (PowerShell, r"dir \\host\share"),
            (PowerShell, r"Get-ChildItem -Path:\\host\share"),
            (PowerShell, "Get-Content README.md,//host/share/x"),
            (PowerShell, r"Get-Content FileSystem::\\host\share\x"),
            (PowerShell, r"Get-Content \\?\UNC\host\share\x"),
            (PowerShell, r"rg foo \\host\share"),
            (Bash, "ls //host/share"),
            (Bash, r#"cat "\\\\host\\share\\x""#),
            (Bash, "grep -f//host/share/x foo"),
            (Bash, "rg -e foo //host/share"),
            (Bash, "rg --files //host/share"),
        ] {
            assert_eq!(free(shell, command), Some(Outside), "{command}");
            assert_eq!(refused(command, &Place { shell, folder: r"\\host\share\shop", held: false }), None, "{command}");
            assert_eq!(refused(command, &Place { shell, folder: r"\\host\other\shop", held: false }), Some(Outside), "{command}");
        }
    }

    /// A link at `at` that leads to the folder `to`: on Windows a junction, which needs no rights of its own.
    pub(crate) fn link(at: &Path, to: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(to, at).unwrap();
        #[cfg(windows)]
        assert!(std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(at).arg(to).output().unwrap().status.success());
    }

    /// Whether this process can follow the link `at`, which it just made. Windows can refuse a process every link, as
    /// its redirection guard does, which an installer hands down to all it starts. It is then said for `test`, straight
    /// to standard error: what a passing test prints stays hidden.
    pub(crate) fn follows_links(test: &str, at: &Path) -> bool {
        const UNTRUSTED_MOUNT_POINT: i32 = 448;
        match std::fs::canonicalize(at) {
            Ok(_) => true,
            Err(error) if cfg!(windows) && error.raw_os_error() == Some(UNTRUSTED_MOUNT_POINT) => {
                use std::io::Write;
                writeln!(std::io::stderr(), "{test}: Windows refuses links in this process, so the cases that must follow one are left out.").unwrap();
                false
            }
            Err(error) => panic!("{test}: the link {} can't be followed: {error}", at.display()),
        }
    }

    /// A project beside a folder with a secret: `link` leads out to that folder, and `near` to the project's own `src`.
    fn shared_shop() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let (shop, outside) = (dir.path().join("shop"), dir.path().join("outside"));
        std::fs::create_dir_all(shop.join("src")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        for file in [shop.join("README.md"), shop.join("src/cart.ts"), outside.join("secret.txt")] {
            std::fs::write(file, "coupon\n").unwrap();
        }
        link(&shop.join("link"), &outside);
        link(&shop.join("near"), &shop.join("src"));
        (dir, shop)
    }

    /// On a shared project a command stays in the folder, wherever in it the path stands and whatever links are on the
    /// way: what leads outside is refused, and the same inside goes ahead.
    #[test]
    fn on_a_shared_project_a_command_stays_in_the_folder() {
        let (_dir, shop) = shared_shop();
        let folder = shop.to_string_lossy().into_owned();
        let held = |shell: Shell, command: &str| refused(command, &Place { shell, folder: &folder, held: true });
        let whole = folder.replace('\\', "/");
        for (shell, command, why) in [
            (Bash, "cat ../../secret.txt", Outside),
            (Bash, "cat \"../outside/secret.txt\"", Outside),
            (Bash, "cat .\"\"./.\"\"./outside.txt", Unclear),
            (Bash, "cat .\\./.\\./outside.txt", Unclear),
            (Bash, "cat .'.'/.'.'/secret.txt", Unclear),
            (Bash, "cat .?/.?/secret.txt", Unclear),
            (Bash, "cat .*/.*/secret.txt", Unclear),
            (Bash, "cat ~/secret.txt", Outside),
            (Bash, "cat \"/etc/passwd\"", Outside),
            (Bash, "cat --file=\"C:\\outside\\secret.txt\"", Unclear),
            // Through a link, by its name or a wildcard.
            (Bash, "cat link/secret.txt", Outside),
            (Bash, "cat \"link/secret.txt\"", Outside),
            (Bash, "cat li*/secret.txt", Outside),
            (Bash, "cat l?nk/secret.txt", Outside),
            (Bash, "cat [l]ink/secret.txt", Outside),
            (Bash, "cat **/secret.txt", Outside),
            (Bash, "ls *", Outside),
            (Bash, "grep -R coupon .", Outside),
            (Bash, "grep -Rn coupon .", Outside),
            (Bash, "rg -L coupon", Outside),
            (Bash, "rg --follow coupon", Outside),
            // On an option, after `=`, or as the next word.
            (Bash, "grep -f/etc/passwd foo", Outside),
            (Bash, "rg -f/etc/passwd foo", Outside),
            (Bash, "rg -f=/etc/passwd foo", Outside),
            (Bash, "grep -nf /etc/passwd foo", Outside),
            (Bash, "grep --file=\"/etc/passwd\" foo", Outside),
            (Bash, "rg --file=\"/etc/passwd\" foo", Outside),
            (Bash, "rg \"--file=/etc/passwd\" foo", Outside),
            (Bash, "grep -flink/secret.txt foo", Outside),
            (Bash, "grep --file=link/secret.txt foo", Outside),
            (Bash, "grep --file link/secret.txt foo", Outside),
            (Bash, "git log -L1,5:link/secret.txt", Outside),
            (Bash, "git diff --no-index README.md link/secret.txt", Outside),
            // Beside what is looked for, and after a revision.
            (Bash, "rg .*/.* src", Unclear),
            (Bash, "rg coupon ../outside", Outside),
            (Bash, "rg -e coupon \"../outside/secret.txt\"", Outside),
            (Bash, "git show HEAD:../outside/secret.txt", Outside),
            (PowerShell, "Get-Content sub/.'.'/.'.'/.'.'/secret.txt", Unclear),
            (PowerShell, "grep \"x' '../outside/secret.txt\" README.md", Unclear),
            (PowerShell, "Get-Content ..\\outside\\secret.txt", Outside),
            (PowerShell, "Get-Content link\\secret.txt", Outside),
            (PowerShell, "Get-Content li*\\secret.txt", Outside),
            (PowerShell, "Get-Content -Path:link\\secret.txt", Outside),
            (PowerShell, "Get-Content -Path \"link\\secret.txt\"", Outside),
            (PowerShell, "Get-Content README.md,link\\secret.txt", Outside),
            (PowerShell, "Get-Content README.md, \"link\\secret.txt\"", Outside),
            (PowerShell, "Get-Content ~\\secret.txt", Outside),
            (PowerShell, "Get-ChildItem Env:", Outside),
        ] {
            assert_eq!(held(shell, command), Some(why), "{command}");
        }
        let inside = [
            (Bash, "cat src/cart.ts".to_string()),
            (Bash, "cat \"src/cart.ts\"".into()),
            (Bash, format!("cat \"{whole}/src/cart.ts\"")),
            (Bash, "cat s*/*.ts".into()),
            (Bash, "ls *.md".into()),
            (Bash, "grep -rn coupon src".into()),
            (Bash, "grep -fREADME.md src/cart.ts".into()),
            (Bash, "grep \"--file=README.md\" src/cart.ts".into()),
            (Bash, "grep --file=\"README.md\" src/cart.ts".into()),
            (Bash, "rg \"a|b\" src".into()),
            (Bash, "rg \"apply.*coupon\" src".into()),
            (Bash, "rg \"std::fs\" src".into()),
            (Bash, "rg \"// TODO\" src".into()),
            (Bash, "rg \".*coupon\" src".into()),
            (Bash, "git show HEAD:README.md".into()),
            (Bash, "git log --format=\"%h: %s\" -10".into()),
            (Bash, "git log --since=\"2026-01-01 12:00\"".into()),
            (Bash, "git log --oneline -5".into()),
            (Bash, "git log -L1,5:src/cart.ts".into()),
            (Bash, "git diff HEAD~1..HEAD -- src/cart.ts".into()),
            (PowerShell, "Get-Content src\\cart.ts".into()),
            (PowerShell, "Select-String \"// TODO\" src/app.js".into()),
            (PowerShell, "Get-Content README.md, \"src\\cart.ts\"".into()),
            (PowerShell, "Get-ChildItem -Recurse -Name | Select-Object -First 50".into()),
        ];
        for (shell, command) in &inside {
            assert_eq!(held(*shell, command), None, "{command}");
        }
        // Through a link that stays inside.
        if follows_links("on_a_shared_project_a_command_stays_in_the_folder", &shop.join("near")) {
            for (shell, command) in [
                (Bash, "cat near/cart.ts"),
                (Bash, "cat ne*/cart.ts"),
                (Bash, "grep --file near/cart.ts README.md"),
                (PowerShell, "Get-Content -Path:near\\cart.ts"),
            ] {
                assert_eq!(held(shell, command), None, "{command}");
            }
        }
        // A file's name that a wildcard would turn into an option.
        assert_eq!(held(Bash, "rg coupon *.md"), None);
        std::fs::write(shop.join("--pre=tool.md"), "").unwrap();
        assert_eq!(held(Bash, "rg coupon *.md"), Some(Unclear));
        assert_eq!(held(Bash, "rg coupon src/*.ts"), None);
    }

    /// The patterns of Claude Code's own searches are followed as far as a search follows them: through a wildcard that
    /// matches a link, and not past a `**`.
    #[test]
    fn a_search_pattern_is_no_way_out_through_a_link() {
        let (_dir, shop) = shared_shop();
        let folder = shop.to_string_lossy().into_owned();
        for (pattern, inside) in [
            ("**/secret.txt", true),
            ("src/**/*.ts", true),
            ("src/*.ts", true),
            ("*.md", true),
            ("link/*.txt", false),
            ("li*/secret.txt", false),
            ("l?nk/**", false),
            ("{link,src}/*", false),
            ("{src/x,link}/*", false),
        ] {
            assert_eq!(resolves_inside(&folder, &shop, pattern, Marks::Search), inside, "{pattern}");
        }
        if follows_links("a_search_pattern_is_no_way_out_through_a_link", &shop.join("near")) {
            assert!(resolves_inside(&folder, &shop, "ne*/cart.ts", Marks::Search), "through a link that stays inside");
        }
    }
}
