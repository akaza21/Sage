//! Strict read-only verb flag allow-lists used by `shell_classify` (`W1`).

#[derive(Clone, Copy)]
pub(super) struct FlagSpec {
    pub(super) short_bool: &'static str,
    pub(super) short_val: &'static str,
    pub(super) long_bool: &'static str,
    pub(super) long_val: &'static str,
    pub(super) allow_numeric_dash: bool,
    pub(super) allow_slash_switches: &'static str,
    pub(super) max_positionals: Option<usize>,
    pub(super) allow_globs: bool,
    pub(super) allow_win_paths: bool,
}

pub(super) const LS_SPEC: FlagSpec = FlagSpec {
    short_bool: "aAlhRrtsS1dFinUvpGgomCxLHQN",
    short_val: "Iw",
    long_bool: "--all --almost-all --human-readable --recursive --reverse --directory --classify --inode --numeric-uid-gid --size --full-time --group-directories-first",
    long_val: "--color --sort --time --time-style --format --indicator-style --hide --ignore --quoting-style",
    allow_numeric_dash: false,
    allow_slash_switches: "",
    max_positionals: None,
    allow_globs: true,
    allow_win_paths: false,
};

pub(super) const DIR_SPEC: FlagSpec = FlagSpec {
    allow_slash_switches: "/a /b /d /l /n /o /q /s /t /w",
    allow_win_paths: true,
    ..LS_SPEC
};

pub(super) const PWD_SPEC: FlagSpec = FlagSpec {
    short_bool: "LP",
    short_val: "",
    long_bool: "--logical --physical",
    long_val: "",
    allow_numeric_dash: false,
    allow_slash_switches: "",
    max_positionals: Some(0),
    allow_globs: false,
    allow_win_paths: false,
};

pub(super) const CAT_SPEC: FlagSpec = FlagSpec {
    short_bool: "AbeEnstTuv",
    short_val: "",
    long_bool: "--show-all --number-nonblank --show-ends --number --squeeze-blank --show-tabs --show-nonprinting",
    long_val: "",
    allow_numeric_dash: false,
    allow_slash_switches: "",
    max_positionals: None,
    allow_globs: false,
    allow_win_paths: false,
};

pub(super) const HEAD_TAIL_SPEC: FlagSpec = FlagSpec {
    short_bool: "qvz",
    short_val: "nc",
    long_bool: "--quiet --silent --verbose --zero-terminated",
    long_val: "--lines --bytes",
    allow_numeric_dash: true,
    allow_slash_switches: "",
    max_positionals: None,
    allow_globs: false,
    allow_win_paths: false,
};

pub(super) const WC_SPEC: FlagSpec = FlagSpec {
    short_bool: "cmlLw",
    short_val: "",
    long_bool: "--bytes --chars --lines --max-line-length --words",
    long_val: "",
    allow_numeric_dash: false,
    allow_slash_switches: "",
    max_positionals: None,
    allow_globs: false,
    allow_win_paths: false,
};

pub(super) const RG_SPEC: FlagSpec = FlagSpec {
    short_bool: "isSnNHIlcvwFPUzauL0qo",
    short_val: "efgtTABCmdj",
    long_bool: "--files --files-with-matches --files-without-match --count --count-matches --ignore-case --smart-case --case-sensitive --line-number --no-line-number --column --with-filename --no-filename --no-heading --heading --hidden --no-ignore --fixed-strings --word-regexp --invert-match --multiline --only-matching --vimgrep --json --stats --sort-files --follow --text --quiet --null",
    long_val: "--regexp --file --glob --iglob --type --type-not --after-context --before-context --context --max-count --max-depth --max-columns --color --sort --sortr --threads",
    allow_numeric_dash: false,
    allow_slash_switches: "",
    max_positionals: None,
    allow_globs: true,
    allow_win_paths: false,
};

pub(super) const GREP_SPEC: FlagSpec = FlagSpec {
    short_bool: "ivnHhlLcwxEGPoqsrRaIZbu",
    short_val: "efmABC",
    long_bool: "--extended-regexp --fixed-strings --basic-regexp --perl-regexp --ignore-case --invert-match --word-regexp --line-regexp --count --files-with-matches --files-without-match --line-number --with-filename --no-filename --only-matching --quiet --silent --recursive --dereference-recursive --no-messages --text --null",
    long_val: "--regexp --file --max-count --after-context --before-context --context --include --exclude --exclude-dir --color --colour --binary-files --devices --directories",
    allow_numeric_dash: false,
    allow_slash_switches: "",
    max_positionals: None,
    allow_globs: false,
    allow_win_paths: false,
};

pub(super) const WHICH_SPEC: FlagSpec = FlagSpec {
    short_bool: "asptP",
    short_val: "",
    long_bool: "--all",
    long_val: "",
    allow_numeric_dash: false,
    allow_slash_switches: "/r /q /f /t",
    max_positionals: None,
    allow_globs: false,
    allow_win_paths: true,
};

pub(super) const STAT_SPEC: FlagSpec = FlagSpec {
    short_bool: "Lft",
    short_val: "c",
    long_bool: "--dereference --file-system --terse",
    long_val: "--format --printf",
    allow_numeric_dash: false,
    allow_slash_switches: "",
    max_positionals: None,
    allow_globs: false,
    allow_win_paths: false,
};

pub(super) const FILE_SPEC: FlagSpec = FlagSpec {
    short_bool: "biLhksz0",
    short_val: "",
    long_bool: "--brief --mime --mime-type --mime-encoding --dereference --no-dereference --keep-going --print0",
    long_val: "",
    allow_numeric_dash: false,
    allow_slash_switches: "",
    max_positionals: None,
    allow_globs: false,
    allow_win_paths: false,
};

pub(super) const ECHO_SPEC: FlagSpec = FlagSpec {
    short_bool: "neE",
    short_val: "",
    long_bool: "",
    long_val: "",
    allow_numeric_dash: false,
    allow_slash_switches: "",
    max_positionals: None,
    allow_globs: false,
    allow_win_paths: false,
};

pub(super) const TREE_SPEC: FlagSpec = FlagSpec {
    short_bool: "adfilshpugDrtvFCn",
    short_val: "LPI",
    long_bool: "--dirsfirst --noreport --gitignore",
    long_val: "",
    allow_numeric_dash: false,
    allow_slash_switches: "",
    max_positionals: None,
    allow_globs: false,
    allow_win_paths: false,
};

pub(super) const SORT_SPEC: FlagSpec = FlagSpec {
    short_bool: "bdfghiMnRruVzcC",
    short_val: "kt",
    long_bool: "--ignore-leading-blanks --dictionary-order --ignore-case --general-numeric-sort --human-numeric-sort --numeric-sort --reverse --unique --version-sort --zero-terminated",
    long_val: "--key --field-separator",
    allow_numeric_dash: false,
    allow_slash_switches: "",
    max_positionals: None,
    allow_globs: false,
    allow_win_paths: false,
};

pub(super) const UNIQ_SPEC: FlagSpec = FlagSpec {
    short_bool: "cduiDz",
    short_val: "fsw",
    long_bool: "--count --repeated --unique --ignore-case --zero-terminated",
    long_val: "--skip-fields --skip-chars --check-chars",
    allow_numeric_dash: false,
    allow_slash_switches: "",
    max_positionals: Some(1),
    allow_globs: false,
    allow_win_paths: false,
};

pub(super) const CUT_SPEC: FlagSpec = FlagSpec {
    short_bool: "nsz",
    short_val: "bcfd",
    long_bool: "--only-delimited --zero-terminated --complement",
    long_val: "--bytes --characters --fields --delimiter --output-delimiter",
    allow_numeric_dash: false,
    allow_slash_switches: "",
    max_positionals: None,
    allow_globs: false,
    allow_win_paths: false,
};

pub(super) const TR_SPEC: FlagSpec = FlagSpec {
    short_bool: "cCdst",
    short_val: "",
    long_bool: "--complement --delete --squeeze-repeats --truncate-set1",
    long_val: "",
    allow_numeric_dash: false,
    allow_slash_switches: "",
    max_positionals: None,
    allow_globs: false,
    allow_win_paths: false,
};

pub(super) const FIND_BOOL_PREDS: &str =
    "-not -and -or -a -o -print -print0 -ls -empty -prune -depth -xdev -mount -L -H -P";
pub(super) const FIND_VAL_PREDS: &str = "-name -iname -path -ipath -wholename -iwholename -type -maxdepth -mindepth -size -mtime -mmin -atime -ctime -newer -regex -iregex -regextype -perm -links";

pub(super) const PS_GET_CONTENT_BOOL: &str = "-raw -force";
pub(super) const PS_GET_CONTENT_VAL: &str = "-path -literalpath -totalcount -head -first -tail -last -encoding -delimiter -filter -include -exclude -readcount";
pub(super) const PS_GET_CHILDITEM_BOOL: &str =
    "-force -file -directory -recurse -name -hidden -readonly -system -followsymlink";
pub(super) const PS_GET_CHILDITEM_VAL: &str =
    "-path -literalpath -filter -include -exclude -depth -attributes";
pub(super) const PS_SELECT_STRING_BOOL: &str =
    "-casesensitive -simplematch -allmatches -list -notmatch -quiet -raw -noemphasis";
pub(super) const PS_SELECT_STRING_VAL: &str =
    "-pattern -path -literalpath -context -encoding -include -exclude -culture";
pub(super) const PS_SELECT_OBJECT_BOOL: &str = "-unique";
pub(super) const PS_SELECT_OBJECT_VAL: &str =
    "-property -first -last -skip -skiplast -index -excludeproperty -expandproperty";
pub(super) const PS_MEASURE_OBJECT_BOOL: &str =
    "-line -word -character -sum -average -maximum -minimum -allstats -ignorewhitespace";
pub(super) const PS_MEASURE_OBJECT_VAL: &str = "-property";
pub(super) const PS_WHERE_OBJECT_VAL: &str = "-property -eq -ne -gt -ge -lt -le -like -notlike -match -notmatch -contains -notcontains -in -notin -ceq -cne -clike -cmatch";

pub(super) const GIT_STATUS_SPEC: FlagSpec = FlagSpec {
    short_bool: "sbzv",
    short_val: "u",
    long_bool: "--short --branch --porcelain --ignored --untracked-files --long --no-branch --show-stash --ahead-behind --no-ahead-behind --renames --no-renames",
    long_val: "--porcelain --untracked-files --ignored --ignore-submodules --column",
    allow_numeric_dash: false,
    allow_slash_switches: "",
    max_positionals: None,
    allow_globs: false,
    allow_win_paths: false,
};

pub(super) const GIT_DIFF_SPEC: FlagSpec = FlagSpec {
    short_bool: "puwbRMCscm",
    short_val: "USGL",
    long_bool: "--staged --cached --stat --numstat --shortstat --summary --name-only --name-status --raw --patch --ignore-space-change --ignore-all-space --ignore-blank-lines --no-index --no-color --color --no-ext-diff --no-textconv --check --compact-summary --dirstat --full-index --binary --minimal --patience --histogram --word-diff --exit-code --quiet --no-patch --cc --first-parent",
    long_val: "--unified --color --word-diff --diff-filter --stat --src-prefix --dst-prefix --abbrev --find-renames --find-copies --relative --inter-hunk-context --algorithm --submodule",
    allow_numeric_dash: false,
    allow_slash_switches: "",
    max_positionals: None,
    allow_globs: false,
    allow_win_paths: false,
};

pub(super) const GIT_LOG_SPEC: FlagSpec = FlagSpec {
    short_bool: "pswbcmq",
    short_val: "nUSGL",
    long_bool: "--oneline --stat --numstat --shortstat --summary --name-only --name-status --graph --decorate --no-decorate --all --branches --tags --remotes --first-parent --no-merges --merges --reverse --follow --patch --no-patch --raw --full-diff --abbrev-commit --no-abbrev-commit --topo-order --date-order --author-date-order --no-color --color --no-ext-diff --no-textconv --check --cc --parents --children --left-right --cherry-mark --cherry-pick --boundary --simplify-by-decoration --ancestry-path --dense --sparse --full-history --simplify-merges --quiet --numbered --email --no-email",
    long_val: "--max-count --skip --since --after --until --before --author --committer --grep --format --pretty --date --decorate --color --diff-filter --abbrev --unified --relative --branches --tags --remotes --glob --exclude",
    allow_numeric_dash: true,
    allow_slash_switches: "",
    max_positionals: None,
    allow_globs: false,
    allow_win_paths: false,
};

pub(super) const GIT_LS_FILES_SPEC: FlagSpec = FlagSpec {
    short_bool: "cdoisukmvtz",
    short_val: "xX",
    long_bool: "--cached --deleted --others --ignored --stage --unmerged --killed --modified --exclude-standard --full-name --deduplicate --directory --no-empty-directory --error-unmatch --eol --sparse",
    long_val: "--exclude --exclude-from --exclude-per-directory --format --abbrev --with-tree",
    allow_numeric_dash: false,
    allow_slash_switches: "",
    max_positionals: None,
    allow_globs: false,
    allow_win_paths: false,
};

pub(super) const GIT_REV_PARSE_SPEC: FlagSpec = FlagSpec {
    short_bool: "q",
    short_val: "",
    long_bool: "--show-toplevel --show-prefix --show-cdup --show-superproject-working-tree --git-dir --git-common-dir --absolute-git-dir --is-inside-git-dir --is-inside-work-tree --is-bare-repository --is-shallow-repository --abbrev-ref --short --verify --quiet --symbolic --symbolic-full-name --all --branches --tags --remotes --head --sq --sq-quote --revs-only --no-revs --flags --no-flags --path-format",
    long_val: "--abbrev-ref --short --branches --tags --remotes --glob --exclude --path-format --git-path --resolve-git-dir --prefix --since --after --until --before --default",
    allow_numeric_dash: false,
    allow_slash_switches: "",
    max_positionals: None,
    allow_globs: false,
    allow_win_paths: false,
};

pub(super) const GIT_BRANCH_SPEC: FlagSpec = FlagSpec {
    short_bool: "arlvi",
    short_val: "",
    long_bool: "--all --remotes --list --verbose --show-current --no-color --color --merged --no-merged --contains --no-contains --points-at --abbrev --no-abbrev --column --no-column --ignore-case",
    long_val: "--format --sort --color --merged --no-merged --contains --no-contains --points-at --abbrev --column",
    allow_numeric_dash: false,
    allow_slash_switches: "",
    max_positionals: Some(0),
    allow_globs: false,
    allow_win_paths: false,
};

pub(super) const GIT_GREP_SPEC: FlagSpec = FlagSpec {
    short_bool: "ivnhHlcwFEGPIzqpW",
    short_val: "efABCm",
    long_bool: "--cached --untracked --no-index --ignore-case --invert-match --line-number --column --full-name --files-with-matches --files-without-match --count --word-regexp --fixed-strings --extended-regexp --basic-regexp --perl-regexp --show-function --function-context --heading --break --and --or --not --all-match --quiet --recurse-submodules --text --null --no-color --color",
    long_val: "--max-count --max-depth --after-context --before-context --context --color --threads --parent-basename",
    allow_numeric_dash: false,
    allow_slash_switches: "",
    max_positionals: None,
    allow_globs: false,
    allow_win_paths: false,
};

pub(super) const GIT_BLAME_SPEC: FlagSpec = FlagSpec {
    short_bool: "ltfnsewbcp",
    short_val: "LCMS",
    long_bool: "--porcelain --line-porcelain --incremental --root --show-stats --show-name --show-number --show-email --score-debug --first-parent --color-lines --color-by-age --no-progress --abbrev",
    long_val: "--date --since --abbrev --contents --reverse --ignore-rev --ignore-revs-file",
    allow_numeric_dash: false,
    allow_slash_switches: "",
    max_positionals: None,
    allow_globs: false,
    allow_win_paths: false,
};

pub(super) const GIT_DESCRIBE_SPEC: FlagSpec = FlagSpec {
    short_bool: "",
    short_val: "",
    long_bool: "--all --tags --contains --long --exact-match --always --first-parent --dirty --broken --debug",
    long_val: "--abbrev --candidates --match --exclude --dirty --broken",
    allow_numeric_dash: false,
    allow_slash_switches: "",
    max_positionals: None,
    allow_globs: false,
    allow_win_paths: false,
};

pub(super) const GIT_LS_TREE_SPEC: FlagSpec = FlagSpec {
    short_bool: "drtlz",
    short_val: "",
    long_bool: "--full-name --full-tree --name-only --name-status --object-only --long --abbrev",
    long_val: "--abbrev --format",
    allow_numeric_dash: false,
    allow_slash_switches: "",
    max_positionals: None,
    allow_globs: false,
    allow_win_paths: false,
};

pub(super) const GIT_CAT_FILE_SPEC: FlagSpec = FlagSpec {
    short_bool: "tsepZ",
    short_val: "",
    long_bool: "--batch --batch-check --batch-all-objects --buffer --unordered --allow-unknown-type --follow-symlinks",
    long_val: "--batch --batch-check --path",
    allow_numeric_dash: false,
    allow_slash_switches: "",
    max_positionals: None,
    allow_globs: false,
    allow_win_paths: false,
};
