//! Least-privilege audits over kubectl JSON: RBAC roles and rendered manifests.
use serde_json::Value;

#[derive(Debug, PartialEq)]
pub struct Finding {
    pub subject: String,
    pub problem: String,
}

fn name_of(v: &Value) -> String {
    v.pointer("/metadata/name")
        .and_then(Value::as_str)
        .unwrap_or("?")
        .to_string()
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|s| s.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

const DANGEROUS: [&str; 3] = ["escalate", "bind", "impersonate"];
const READS: [&str; 3] = ["get", "list", "watch"];

/// Audit the rules of one (Cluster)Role.
pub fn role_findings(role: &Value) -> Vec<Finding> {
    let subject = name_of(role);
    let mut out = Vec::new();
    let rules = role.get("rules").and_then(Value::as_array);
    for rule in rules.into_iter().flatten() {
        let verbs = strings(rule.get("verbs"));
        let resources = strings(rule.get("resources"));
        let mut add = |p: &str| {
            out.push(Finding {
                subject: subject.clone(),
                problem: p.to_string(),
            })
        };
        if verbs.iter().any(|v| v == "*") {
            add("wildcard verb");
        }
        if resources.iter().any(|r| r == "*") {
            add("wildcard resource");
        }
        if verbs.iter().any(|v| DANGEROUS.contains(&v.as_str())) {
            add("privilege escalation verb");
        }
        let reads = verbs.iter().any(|v| READS.contains(&v.as_str()));
        if reads && resources.iter().any(|r| r == "secrets") {
            add("reads secrets");
        }
    }
    out
}

/// The items of a kubectl List, or the document itself when it is a single object.
fn items(doc: &Value) -> Vec<&Value> {
    match doc.get("items").and_then(Value::as_array) {
        Some(list) => list.iter().collect(),
        None => vec![doc],
    }
}

/// Audit a `kubectl get clusterroles -o json` list.
pub fn rbac_findings(list: &Value) -> Vec<Finding> {
    items(list).into_iter().flat_map(role_findings).collect()
}

/// True when the image names a digest, or a tag other than `latest`.
/// Only the part after the last `/` can hold a tag: `registry:5000/nginx` has a port, not a tag.
fn is_pinned(image: &str) -> bool {
    let name = image.rsplit('/').next().unwrap_or(image);
    let tag = name.split_once(':').map(|(_, t)| t);
    image.contains('@') || tag.is_some_and(|t| t != "latest")
}

/// Audit rendered manifests: the rules of every role, and the containers of every Deployment.
pub fn manifest_findings(list: &Value) -> Vec<Finding> {
    let mut out = Vec::new();
    for item in items(list) {
        out.extend(role_findings(item));
        if item.get("kind").and_then(Value::as_str) != Some("Deployment") {
            continue;
        }
        let subject = name_of(item);
        let cs = item.pointer("/spec/template/spec/containers");
        for c in cs.and_then(Value::as_array).into_iter().flatten() {
            let image = c.get("image").and_then(Value::as_str).unwrap_or("");
            if !is_pinned(image) {
                out.push(Finding {
                    subject: subject.clone(),
                    problem: "image not pinned".into(),
                });
            }
            if c.pointer("/resources/limits").is_none() {
                out.push(Finding {
                    subject: subject.clone(),
                    problem: "no resource limits".into(),
                });
            }
        }
    }
    out
}

/// True when a rule grants every verb or every resource.
fn grants_wildcard(rule: &Value) -> bool {
    ["/verbs", "/resources"]
        .iter()
        .filter_map(|p| rule.pointer(p)?.as_array())
        .any(|a| a.contains(&Value::from("*")))
}

/// Contract `least-privilege`: a clean audit means no role in the input grants a wildcard verb or resource.
/// A `*` anywhere else (an API group, a container argument) is not such a grant.
pub fn check_least_privilege(list: &Value, findings: &[Finding]) {
    if findings.is_empty() {
        let mut rules = items(list)
            .into_iter()
            .filter_map(|i| i.get("rules")?.as_array())
            .flatten();
        assert!(!rules.any(grants_wildcard));
    }
}

/// Render findings as `subject<TAB>problem` lines.
pub fn render(findings: &[Finding]) -> String {
    findings
        .iter()
        .map(|f| format!("{}\t{}\n", f.subject, f.problem))
        .collect()
}
