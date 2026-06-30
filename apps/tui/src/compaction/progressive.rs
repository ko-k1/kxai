use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const FILLER_WORDS: &[&str] = &[
    "actually",
    "basically",
    "essentially",
    "literally",
    "practically",
    "virtually",
    "quite",
    "rather",
    "somewhat",
    "fairly",
    "pretty",
    "just",
    "simply",
    "merely",
    "truly",
    "indeed",
    "certainly",
    "obviously",
    "clearly",
    "definitely",
    "absolutely",
    "surely",
    "undoubtedly",
    "indubitably",
    "presumably",
    "arguably",
    "importantly",
    "significantly",
    "notably",
    "interestingly",
    "frankly",
    "honestly",
    "seriously",
    "admittedly",
    "moreover",
    "furthermore",
    "additionally",
    "in addition",
    "nevertheless",
    "nonetheless",
    "notwithstanding",
    "therefore",
    "thus",
    "hence",
    "consequently",
    "accordingly",
    "meanwhile",
    "subsequently",
    "ultimately",
    "eventually",
];

const SYNONYM_MAP: &[(&str, &str)] = &[
    ("utilize", "use"),
    ("utilises", "uses"),
    ("utilised", "used"),
    ("utilization", "use"),
    (" utilise ", " use "),
    ("implement", "do"),
    ("implementation", "impl"),
    ("demonstrate", "show"),
    ("demonstrates", "shows"),
    ("sufficient", "enough"),
    ("insufficient", "not enough"),
    ("numerous", "many"),
    ("multiple", "many"),
    ("facilitate", "help"),
    ("facilitates", "helps"),
    ("endeavor", "try"),
    ("endeavours", "tries"),
    ("commence", "start"),
    ("commences", "starts"),
    ("terminate", "end"),
    ("terminates", "ends"),
    ("approximately", "~"),
    ("approximately", "~"),
    ("subsequent", "next"),
    ("preceding", "prior"),
    ("currently", "now"),
    ("presently", "now"),
    ("additional", "extra"),
    ("additional", "more"),
    ("frequently", "often"),
    ("typically", "usually"),
    ("regarding", "about"),
    ("concerning", "about"),
];

const PHRASE_MAP: &[(&str, &str)] = &[
    ("leads to", "→"),
    ("results in", "→"),
    ("leads to the", "→"),
    ("as a result of", "due to"),
    ("in order to", "to"),
    ("in the event that", "if"),
    ("on the other hand", "however"),
    ("at this point in time", "now"),
    ("due to the fact that", "because"),
    ("in the case of", "for"),
    ("in the context of", "in"),
    ("with the exception of", "except"),
    ("in spite of the fact that", "although"),
    ("it is worth noting that", ""),
    ("it should be noted that", ""),
    ("it is important to note that", ""),
    ("it is interesting to note that", ""),
];

pub struct OffloadStore {
    inner: Mutex<HashMap<String, OffloadEntry>>,
}

struct OffloadEntry {
    content: String,
    created: Instant,
}

impl OffloadStore {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(HashMap::new()),
        }
    }

    pub fn store(&self, id: &str, content: &str) {
        let mut inner = self.inner.lock().unwrap();
        inner.insert(
            id.to_string(),
            OffloadEntry {
                content: content.to_string(),
                created: Instant::now(),
            },
        );
        // Clean old entries
        inner.retain(|_, e| e.created.elapsed() < Duration::from_secs(3600));
    }

    pub fn retrieve(&self, id: &str) -> Option<String> {
        let mut inner = self.inner.lock().unwrap();
        inner.remove(id).map(|e| e.content)
    }
}

pub fn progressive_disclosure(
    content: &str,
    tool: &str,
    store: &OffloadStore,
) -> (String, Option<String>) {
    let lines = content.lines().count();
    let bytes = content.len();

    if lines <= 5 && bytes <= 512 {
        return (content.to_string(), None);
    }

    let id = format!("offload-{}", simple_hash(content));
    let summary = match tool {
        "bash" => summarize_bash(content, lines),
        "read" => summarize_read(content, lines),
        "grep" => summarize_grep(content, lines),
        "glob" => summarize_glob(content, lines),
        _ => summarize_default(content, lines),
    };

    let offload_text = format!(
        "[{lines} lines, {bytes}B]\n{summary}\nFull output offloaded. Use \"kxai fetch {id}\" to retrieve."
    );

    store.store(&id, content);
    (offload_text, Some(id))
}

fn summarize_bash(content: &str, lines: usize) -> String {
    let lines_v: Vec<&str> = content.lines().collect();
    let mut preview = String::new();
    for line in lines_v.iter().take(5) {
        let truncated: String = line.chars().take(120).collect();
        preview.push_str(&truncated);
        preview.push('\n');
    }
    if lines > 5 {
        preview.push_str("...\n");
        for line in lines_v.iter().rev().take(3).rev() {
            preview.push_str(line);
            preview.push('\n');
        }
    }
    preview
}

fn summarize_read(content: &str, lines: usize) -> String {
    let lines_v: Vec<&str> = content.lines().collect();
    let mut preview = format!("--- {lines} lines total ---\n");
    for line in lines_v.iter().take(10) {
        preview.push_str(line);
        preview.push('\n');
    }
    if lines > 10 {
        preview.push_str("...\n");
        for line in lines_v.iter().rev().take(5).rev() {
            preview.push_str(line);
            preview.push('\n');
        }
    }
    preview
}

fn summarize_grep(content: &str, lines: usize) -> String {
    let lines_v: Vec<&str> = content.lines().collect();
    format!(
        "{} matches\n{}",
        lines,
        lines_v
            .iter()
            .take(20)
            .map(|l| {
                let truncated: String = l.chars().take(100).collect();
                truncated
            })
            .collect::<Vec<_>>()
            .join("\n")
    )
}

fn summarize_glob(content: &str, lines: usize) -> String {
    format!("{} files\n", lines)
}

fn simple_hash(s: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut hasher);
    hasher.finish()
}

fn summarize_default(content: &str, lines: usize) -> String {
    let truncated: String = content.chars().take(200).collect();
    format!("{truncated}...")
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EscalationLevel {
    Off,
    Lean,
    Ultra,
    Ceiling,
}

pub fn compute_escalation_level(fill_pct: f64) -> EscalationLevel {
    if fill_pct >= 0.85 {
        EscalationLevel::Ceiling
    } else if fill_pct >= 0.75 {
        EscalationLevel::Ultra
    } else if fill_pct >= 0.50 {
        EscalationLevel::Lean
    } else {
        EscalationLevel::Off
    }
}

pub fn auto_escalate(content: &str, level: EscalationLevel) -> String {
    match level {
        EscalationLevel::Off => content.to_string(),
        EscalationLevel::Lean => apply_lean(content),
        EscalationLevel::Ultra => apply_ultra(content),
        EscalationLevel::Ceiling => apply_ceiling(content),
    }
}

fn apply_lean(content: &str) -> String {
    let mut result = content.to_string();

    for word in FILLER_WORDS {
        if let Ok(re) = regex::Regex::new(&format!(r"\b{word}\b")) {
            result = re.replace_all(&result, "").to_string();
        }
    }

    for (from, to) in SYNONYM_MAP {
        result = result.replace(from, to);
    }

    if let Ok(re) = regex::Regex::new(r"  +") {
        result = re.replace_all(&result, " ").to_string();
    }

    result
}

fn apply_ultra(content: &str) -> String {
    let mut result = apply_lean(content);

    for (from, to) in PHRASE_MAP {
        result = result.replace(from, to);
    }

    if let Ok(re) = regex::Regex::new(
        r"(?i)\b(?:let's|let me|I think|I believe|I would|it seems|as you can|please note|note that)\b.*?[.!\n]",
    ) {
        result = re.replace_all(&result, "").to_string();
    }

    if let Ok(re) = regex::Regex::new(r"(?m)^[\s]*[-*]\s+") {
        result = re.replace_all(&result, "• ").to_string();
    }

    result
}

fn apply_ceiling(content: &str) -> String {
    let ultra = apply_ultra(content);
    let lines: Vec<&str> = ultra.lines().collect();

    if lines.len() <= 30 {
        return ultra;
    }

    let mut result = String::new();
    for line in lines.iter().take(10) {
        result.push_str(line);
        result.push('\n');
    }
    result.push_str(&format!("... {} lines omitted\n", lines.len() - 15));
    for line in lines.iter().rev().take(5).rev() {
        result.push_str(line);
        result.push('\n');
    }
    result
}
