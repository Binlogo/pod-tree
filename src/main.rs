use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fs;
use std::path::PathBuf;

use clap::Parser;
use serde_yaml::Value;

/// Display a tree visualization of a CocoaPods `Podfile.lock` dependency graph,
/// similar to the `cargo tree` command.
#[derive(Parser, Debug)]
#[command(name = "pod-tree")]
#[command(about = "Display a dependency tree from a CocoaPods Podfile.lock", long_about = None)]
struct Cli {
    /// Path to the Podfile.lock
    #[arg(long = "lockfile", value_name = "LOCKFILE", default_value = "Podfile.lock")]
    lockfile: PathBuf,

    /// Show reverse dependencies for the given package
    #[arg(short = 'i', long = "invert")]
    invert: bool,

    /// Maximum display depth of the dependency tree (1 = direct dependencies)
    #[arg(long = "depth", value_name = "DEPTH")]
    depth: Option<usize>,

    /// Package to focus on (required with --invert)
    #[arg(value_name = "PACKAGE")]
    package: Option<String>,
}

fn main() {
    if let Err(err) = run() {
        eprintln!("pod-tree: {err}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let cli = Cli::parse();

    let contents = fs::read_to_string(&cli.lockfile)
        .map_err(|e| format!("failed to read {}: {e}", cli.lockfile.display()))?;

    let yaml: Value = serde_yaml::from_str(&contents)
        .map_err(|e| format!("failed to parse {} as YAML: {e}", cli.lockfile.display()))?;

    let (graph, base_to_labels, roots) = build_graph(&yaml);

    let file_name = cli
        .lockfile
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Podfile.lock");

    let max_depth = cli.depth;

    if cli.invert {
        let package = cli
            .package
            .as_ref()
            .ok_or_else(|| "a PACKAGE must be specified when using --invert".to_string())?;

        let base = base_name_from_spec(package);
        let target_label = if let Some(labels) = base_to_labels.get(&base) {
            labels.first().cloned().unwrap_or(base.clone())
        } else {
            base.clone()
        };

        // Build reverse dependency graph (child -> parents)
        let mut reverse: HashMap<String, Vec<String>> = HashMap::new();
        for (parent, children) in &graph {
            reverse.entry(parent.clone()).or_default();
            for child in children {
                reverse.entry(child.clone()).or_default().push(parent.clone());
            }
        }

        if !reverse.contains_key(&target_label) {
            return Err(
                format!("package '{}' not found in {}", package, file_name).into(),
            );
        }

        println!("{}", file_name);
        let mut seen = HashSet::new();
        print_subtree(&target_label, &reverse, &mut seen, "", true, 1, max_depth);
        return Ok(());
    }

    if let Some(package) = cli.package.as_ref() {
        let base = base_name_from_spec(package);
        let target_label = if let Some(labels) = base_to_labels.get(&base) {
            labels.first().cloned().unwrap_or(base.clone())
        } else {
            base.clone()
        };

        if !graph.contains_key(&target_label) {
            return Err(format!("package '{}' not found in {}", package, file_name).into());
        }

        println!("{}", file_name);
        let mut seen = HashSet::new();
        print_subtree(&target_label, &graph, &mut seen, "", true, 1, max_depth);
        return Ok(());
    }

    if roots.is_empty() {
        println!("{} (no dependencies found)", file_name);
        return Ok(());
    }

    println!("{}", file_name);

    let mut seen = HashSet::new();
    let last_root = roots.len().saturating_sub(1);
    for (idx, root) in roots.iter().enumerate() {
        let is_last = idx == last_root;
        print_subtree(root, &graph, &mut seen, "", is_last, 1, max_depth);
    }

    Ok(())
}

/// Build an adjacency list for the dependency graph and determine the root pods.
fn build_graph(
    yaml: &Value,
) -> (
    HashMap<String, Vec<String>>,
    HashMap<String, Vec<String>>,
    Vec<String>,
) {
    let mut raw_adj: HashMap<String, Vec<String>> = HashMap::new();
    let mut base_to_labels: HashMap<String, Vec<String>> = HashMap::new();

    // Parse PODS section
    if let Some(pods_value) = get_section(yaml, "PODS") {
        if let Some(pods) = pods_value.as_sequence() {
            for item in pods {
                match item {
                    Value::String(s) => {
                        let label = s.trim().to_string();
                        if !label.is_empty() {
                            let base = base_name_from_spec(&label);
                            base_to_labels
                                .entry(base)
                                .or_default()
                                .push(label.clone());
                            raw_adj.entry(label).or_default();
                        }
                    }
                    Value::Mapping(map) => {
                        for (k, v) in map {
                            let key_str = match k.as_str() {
                                Some(s) => s.trim(),
                                None => continue,
                            };
                            if key_str.is_empty() {
                                continue;
                            }
                            let label = key_str.to_string();
                            let base = base_name_from_spec(key_str);
                            base_to_labels
                                .entry(base)
                                .or_default()
                                .push(label.clone());

                            let mut deps: Vec<String> = Vec::new();
                            if let Value::Sequence(seq) = v {
                                for dep in seq {
                                    if let Value::String(dep_str) = dep {
                                        let dep_str = dep_str.trim();
                                        if dep_str.is_empty() {
                                            continue;
                                        }
                                        deps.push(dep_str.to_string());
                                    }
                                }
                            }

                            raw_adj.entry(label).or_insert(deps);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    // Resolve dependency specs to actual pod labels
    let mut graph: HashMap<String, Vec<String>> = HashMap::new();

    for (label, deps) in raw_adj.iter() {
        let mut resolved_children: Vec<String> = Vec::new();
        for dep in deps {
            let base = base_name_from_spec(dep);

            if let Some(labels) = base_to_labels.get(&base) {
                // Prefer the first matching label for this base name.
                if let Some(first) = labels.first() {
                    resolved_children.push(first.clone());
                    continue;
                }
            }

            // If we cannot resolve, treat the base name as a leaf node.
            resolved_children.push(base.clone());
            base_to_labels
                .entry(base.clone())
                .or_default()
                .push(base.clone());
        }
        graph.insert(label.clone(), resolved_children);
    }

    // Ensure every pod label has an entry in the adjacency list
    for labels in base_to_labels.values() {
        for label in labels {
            graph.entry(label.clone()).or_insert_with(Vec::new);
        }
    }

    // Determine roots from DEPENDENCIES, if present
    let mut roots: Vec<String> = Vec::new();

    if let Some(deps_value) = get_section(yaml, "DEPENDENCIES") {
        if let Some(deps) = deps_value.as_sequence() {
            for item in deps {
                if let Value::String(s) = item {
                    let s = s.trim();
                    if s.is_empty() {
                        continue;
                    }
                    let base = base_name_from_spec(s);
                    let label = if let Some(labels) = base_to_labels.get(&base) {
                        labels.first().cloned().unwrap_or(base.clone())
                    } else {
                        base.clone()
                    };

                    if !roots.contains(&label) {
                        roots.push(label);
                    }
                }
            }
        }
    }

    // Fallback: if no DEPENDENCIES section, use pods without incoming edges as roots.
    if roots.is_empty() {
        let mut children: HashSet<String> = HashSet::new();
        for deps in graph.values() {
            for dep in deps {
                children.insert(dep.clone());
            }
        }

        for label in graph.keys() {
            if !children.contains(label) {
                roots.push(label.clone());
            }
        }

        roots.sort();
    }

    (graph, base_to_labels, roots)
}

fn get_section<'a>(root: &'a Value, name: &str) -> Option<&'a Value> {
    let mapping = root.as_mapping()?;
    let key = Value::String(name.to_string());
    mapping.get(&key)
}

/// Extract the pod/spec base name from a specification string.
///
/// Examples:
/// - "AFNetworking (2.5.4)"           -> "AFNetworking"
/// - "AFNetworking/NSURLSession (= 2.5.4)" -> "AFNetworking/NSURLSession"
/// - "Alamofire (~> 4.0)"            -> "Alamofire"
fn base_name_from_spec(spec: &str) -> String {
    spec.split_whitespace().next().unwrap_or("").to_string()
}

fn print_subtree(
    node: &str,
    graph: &HashMap<String, Vec<String>>,
    seen: &mut HashSet<String>,
    prefix: &str,
    is_last: bool,
    current_depth: usize,
    max_depth: Option<usize>,
) {
    let connector = if is_last { "└── " } else { "├── " };

    if prefix.is_empty() {
        // First level under the lockfile name
        println!("{}{}", connector, node);
    } else {
        println!("{}{}{}", prefix, connector, node);
    }

    // Avoid infinite recursion on cycles / shared dependencies
    if !seen.insert(node.to_string()) {
        return;
    }

    // Enforce depth limit: do not traverse children if we've reached max_depth
    if let Some(max) = max_depth {
        if current_depth >= max {
            return;
        }
    }

    let children = match graph.get(node) {
        Some(c) if !c.is_empty() => c,
        _ => return,
    };

    let new_prefix = if prefix.is_empty() {
        if is_last { "    " } else { "│   " }
    } else if is_last {
        "    "
    } else {
        "│   "
    };

    let last_idx = children.len().saturating_sub(1);
    for (idx, child) in children.iter().enumerate() {
        let child_last = idx == last_idx;
        let mut combined_prefix = String::new();
        if !prefix.is_empty() {
            combined_prefix.push_str(prefix);
        }
        combined_prefix.push_str(new_prefix);
        print_subtree(child, graph, seen, &combined_prefix, child_last, current_depth + 1, max_depth);
    }
}
