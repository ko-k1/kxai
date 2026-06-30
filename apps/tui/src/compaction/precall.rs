struct RewriteRule {
    pattern: &'static str,
    rewrite: &'static str,
}

const REWRITE_RULES: &[RewriteRule] = &[
    RewriteRule {
        pattern: r"^npm install",
        rewrite: "npm install --silent",
    },
    RewriteRule {
        pattern: r"^npm ci",
        rewrite: "npm ci --silent",
    },
    RewriteRule {
        pattern: r"^npm (run |)(build|test|lint)",
        rewrite: "npm $1$2 --silent",
    },
    RewriteRule {
        pattern: r"^yarn (install|add|build|test)",
        rewrite: "yarn $1 --silent",
    },
    RewriteRule {
        pattern: r"^cargo build",
        rewrite: "cargo build --quiet",
    },
    RewriteRule {
        pattern: r"^cargo test",
        rewrite: "cargo test --quiet",
    },
    RewriteRule {
        pattern: r"^cargo check",
        rewrite: "cargo check --quiet",
    },
    RewriteRule {
        pattern: r"^pip install",
        rewrite: "pip install --quiet",
    },
    RewriteRule {
        pattern: r"^pip3 install",
        rewrite: "pip3 install --quiet",
    },
    RewriteRule {
        pattern: r"^pytest",
        rewrite: "pytest --quiet",
    },
    RewriteRule {
        pattern: r"^curl ",
        rewrite: "curl -s ",
    },
    RewriteRule {
        pattern: r"^docker build",
        rewrite: "docker build --quiet",
    },
    RewriteRule {
        pattern: r"^docker pull",
        rewrite: "docker pull --quiet",
    },
    RewriteRule {
        pattern: r"^docker push",
        rewrite: "docker push --quiet",
    },
    RewriteRule {
        pattern: r"^make ",
        rewrite: "make --silent ",
    },
    RewriteRule {
        pattern: r"^systemctl ",
        rewrite: "systemctl --quiet ",
    },
    RewriteRule {
        pattern: r"^git log",
        rewrite: "git log --oneline",
    },
    RewriteRule {
        pattern: r"^git status",
        rewrite: "git status --short",
    },
    RewriteRule {
        pattern: r"^git diff",
        rewrite: "git diff --no-color",
    },
    RewriteRule {
        pattern: r"^grep ",
        rewrite: "grep --color=never ",
    },
    RewriteRule {
        pattern: r"^rg ",
        rewrite: "rg --color=never ",
    },
    RewriteRule {
        pattern: r"^tree ",
        rewrite: "tree -I 'node_modules|.git|target|dist|build|__pycache__|.ruff_cache|.mypy_cache|*.pyc'",
    },
];

pub fn rewrite_command(command: &str) -> String {
    for rule in REWRITE_RULES {
        if let Ok(re) = regex::Regex::new(rule.pattern) {
            if re.is_match(command) {
                return re.replace(command, rule.rewrite).to_string();
            }
        }
    }
    command.to_string()
}

const MINIFIED_EXTENSIONS: &[&str] = &["min.js", "min.css", "bundle.js"];

const BLOCKED_PATTERNS: &[&str] = &[
    "node_modules/",
    "vendor/",
    ".git/",
    "package-lock.json",
    "yarn.lock",
    "pnpm-lock.yaml",
    "bun.lock",
    "Cargo.lock",
    "Gemfile.lock",
    "dist/",
    "build/",
    ".next/",
];

pub fn is_minified_or_generated(file_path: &str) -> bool {
    let lower = file_path.to_lowercase();
    for ext in MINIFIED_EXTENSIONS {
        if lower.ends_with(ext) {
            return true;
        }
    }
    for pattern in BLOCKED_PATTERNS {
        if lower.contains(pattern) {
            return true;
        }
    }
    false
}

pub struct PreCallResult {
    pub blocked: bool,
    pub reason: Option<String>,
    pub modified_command: Option<String>,
}

pub fn pre_call_filter(tool: &str, args: &str) -> PreCallResult {
    match tool {
        "bash" => {
            let rewritten = rewrite_command(args);
            PreCallResult {
                blocked: false,
                reason: None,
                modified_command: if rewritten != args {
                    Some(rewritten)
                } else {
                    None
                },
            }
        }
        "read" => {
            let path = args.split_whitespace().next().unwrap_or("");
            if is_minified_or_generated(path) {
                PreCallResult {
                    blocked: true,
                    reason: Some(format!("Skipping minified/generated file: {path}")),
                    modified_command: None,
                }
            } else {
                PreCallResult {
                    blocked: false,
                    reason: None,
                    modified_command: None,
                }
            }
        }
        _ => PreCallResult {
            blocked: false,
            reason: None,
            modified_command: None,
        },
    }
}
