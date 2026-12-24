//! H8a: Per-tool JSON schema cost audit across ask, plan, and build profiles.

use devcode::agent::ToolRegistry;
use devcode::approval::ApprovalPrompt;
use devcode::discipline::compaction::estimate_tokens;
use devcode::profile::Profile;
use devcode::tools::{registry_with_context, MutationContext};
use serde_json::json;
use std::io::{self, Cursor, Write};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct Sink(Arc<Mutex<Vec<u8>>>);
impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn build_registry() -> ToolRegistry {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    std::mem::forget(dir);
    registry_with_context(MutationContext::new(
        root,
        "h8a-audit".into(),
        ApprovalPrompt::new(Cursor::new(Vec::new()), Sink::default(), true, true),
    ))
}

#[test]
fn h8a_per_tool_schema_cost_audit() {
    let reg = build_registry();
    let mut profile_totals = Vec::new();
    for profile in [Profile::Ask, Profile::Plan, Profile::Build] {
        let schemas: Vec<_> = reg
            .schemas()
            .into_iter()
            .filter(|s| profile.is_tool_allowed(&s.name))
            .collect();
        let mut tools_report: Vec<serde_json::Value> = schemas
            .iter()
            .map(|s| {
                let raw = serde_json::to_string(s).unwrap();
                let desc_tok = estimate_tokens(&s.description);
                let params_raw = serde_json::to_string(&s.parameters).unwrap();
                let params_tok = estimate_tokens(&params_raw);
                let total_tok = estimate_tokens(&raw);
                json!({
                    "name": s.name,
                    "bytes": raw.len(),
                    "est_tokens": total_tok,
                    "desc_tokens": desc_tok,
                    "params_tokens": params_tok,
                })
            })
            .collect();
        tools_report.sort_by(|a, b| b["est_tokens"].as_u64().cmp(&a["est_tokens"].as_u64()));
        let full_raw = serde_json::to_string(&schemas).unwrap();
        profile_totals.push(json!({
            "profile": format!("{profile:?}"),
            "tool_count": schemas.len(),
            "total_bytes": full_raw.len(),
            "total_est_tokens": estimate_tokens(&full_raw),
            "tools": tools_report,
        }));
    }
    eprintln!(
        "{}",
        json!({"suite": "H8a-schema-audit", "profiles": profile_totals})
    );
    assert_eq!(profile_totals.len(), 3);
}

fn manage_process_schema() -> serde_json::Value {
    json!({
        "name": "manage_process",
        "description": "Manage background server with approval (start returns when port responds)",
        "parameters": {
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["start", "status", "stop", "list"]
                },
                "command": { "type": "string" },
                "id": { "type": "string" },
                "port": { "type": "integer", "minimum": 1, "maximum": 65535 },
                "ready_timeout_secs": { "type": "integer", "minimum": 1, "maximum": 120 }
            },
            "required": ["action"]
        }
    })
}

fn load_tools_stub_schema() -> serde_json::Value {
    json!({
        "name": "load_tools",
        "description": "Enable deferred tools by name",
        "parameters": {
            "type": "object",
            "properties": {
                "names": {
                    "type": "array",
                    "items": {
                        "type": "string",
                        "enum": ["update_tasks", "start_process", "process_status", "stop_process", "list_processes"]
                    }
                }
            },
            "required": ["names"]
        }
    })
}

fn update_tasks_variants() -> Vec<(&'static str, serde_json::Value, &'static str)> {
    let status_enum = json!(["pending", "in_progress", "completed", "failed", "blocked"]);
    vec![
        (
            "current_restored_enum",
            json!({
                "name": "update_tasks",
                "description": "Track multi-step tasks",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "replace": { "type": "boolean" },
                        "tasks": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "id": { "type": "string" },
                                    "title": { "type": "string" },
                                    "status": { "type": "string", "enum": status_enum },
                                    "required": { "type": "boolean" },
                                    "verification": { "type": "string" },
                                    "note": { "type": "string" }
                                },
                                "required": ["id", "title", "status"]
                            }
                        },
                        "update": {
                            "type": "object",
                            "properties": {
                                "id": { "type": "string" },
                                "status": { "type": "string", "enum": status_enum },
                                "note": { "type": "string" }
                            },
                            "required": ["id", "status"]
                        },
                        "remove": { "type": "array", "items": { "type": "string" } }
                    }
                }
            }),
            "full validation + grammar enum on both tasks[] and update",
        ),
        (
            "h8b_no_update_enum",
            json!({
                "name": "update_tasks",
                "description": "Track multi-step tasks",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "replace": { "type": "boolean" },
                        "tasks": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "id": { "type": "string" },
                                    "title": { "type": "string" },
                                    "status": { "type": "string", "enum": status_enum },
                                    "required": { "type": "boolean" },
                                    "verification": { "type": "string" },
                                    "note": { "type": "string" }
                                },
                                "required": ["id", "title", "status"]
                            }
                        },
                        "update": {
                            "type": "object",
                            "properties": {
                                "id": { "type": "string" },
                                "status": { "type": "string" },
                                "note": { "type": "string" }
                            },
                            "required": ["id", "status"]
                        },
                        "remove": { "type": "array", "items": { "type": "string" } }
                    }
                }
            }),
            "drops grammar constraint on update.status (runtime still validates)",
        ),
        (
            "shared_defs_ref",
            json!({
                "name": "update_tasks",
                "description": "Track multi-step tasks",
                "parameters": {
                    "$defs": { "status": { "type": "string", "enum": status_enum } },
                    "type": "object",
                    "properties": {
                        "replace": { "type": "boolean" },
                        "tasks": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "id": { "type": "string" },
                                    "title": { "type": "string" },
                                    "status": { "$ref": "#/$defs/status" },
                                    "required": { "type": "boolean" },
                                    "verification": { "type": "string" },
                                    "note": { "type": "string" }
                                },
                                "required": ["id", "title", "status"]
                            }
                        },
                        "update": {
                            "type": "object",
                            "properties": {
                                "id": { "type": "string" },
                                "status": { "$ref": "#/$defs/status" },
                                "note": { "type": "string" }
                            },
                            "required": ["id", "status"]
                        },
                        "remove": { "type": "array", "items": { "type": "string" } }
                    }
                }
            }),
            "deduplicates enum via $defs/$ref; some gateways reject $ref",
        ),
        (
            "single_tasks_upsert",
            json!({
                "name": "update_tasks",
                "description": "Track multi-step tasks",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "replace": { "type": "boolean" },
                        "tasks": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "id": { "type": "string" },
                                    "title": { "type": "string" },
                                    "status": { "type": "string", "enum": status_enum },
                                    "required": { "type": "boolean" },
                                    "verification": { "type": "string" },
                                    "note": { "type": "string" }
                                },
                                "required": ["id", "title", "status"]
                            }
                        },
                        "remove": { "type": "array", "items": { "type": "string" } }
                    }
                }
            }),
            "drops redundant update object; keeps full status enum + validation (caller resends title on upsert)",
        ),
    ]
}

struct Workload {
    name: &'static str,
    turns: usize,
    read_only: bool,
    uses_tasks_at: Option<usize>,
    uses_servers_at: Option<usize>,
    avg_non_schema_per_turn: u64,
    avg_growth_per_turn: u64,
}

#[test]
fn h8c_strategy_and_workload_comparison() {
    let reg = build_registry();
    let build_schemas = reg.schemas();
    let json_tok = |v: &serde_json::Value| estimate_tokens(&serde_json::to_string(v).unwrap());
    let list_tok =
        |items: &[serde_json::Value]| estimate_tokens(&serde_json::to_string(items).unwrap());

    let managed_names = [
        "start_process",
        "process_status",
        "stop_process",
        "list_processes",
    ];
    let to_json = |s: &devcode::agent::ToolSchema| serde_json::to_value(s).unwrap();
    let build_json: Vec<serde_json::Value> = build_schemas.iter().map(to_json).collect();
    let ask_json: Vec<serde_json::Value> = build_schemas
        .iter()
        .filter(|s| Profile::Ask.is_tool_allowed(&s.name))
        .map(to_json)
        .collect();
    let core_build_json: Vec<serde_json::Value> = build_schemas
        .iter()
        .filter(|s| s.name != "update_tasks" && !managed_names.contains(&s.name.as_str()))
        .map(to_json)
        .collect();
    let managed_json: Vec<serde_json::Value> = build_schemas
        .iter()
        .filter(|s| managed_names.contains(&s.name.as_str()))
        .map(to_json)
        .collect();
    let tasks_json: serde_json::Value = build_schemas
        .iter()
        .find(|s| s.name == "update_tasks")
        .map(to_json)
        .unwrap();

    // Managed process consolidation delta.
    let managed_4_bytes = serde_json::to_string(&managed_json).unwrap().len();
    let managed_4_tok = list_tok(&managed_json);
    let consolidated_mp = manage_process_schema();
    let consolidated_mp_bytes = serde_json::to_string(&consolidated_mp).unwrap().len();
    let consolidated_mp_tok = json_tok(&consolidated_mp);

    // Consolidated Build schema list.
    let mut consolidated_build: Vec<serde_json::Value> = build_schemas
        .iter()
        .filter(|s| !managed_names.contains(&s.name.as_str()))
        .map(to_json)
        .collect();
    consolidated_build.push(consolidated_mp.clone());
    let consolidated_build_tok = list_tok(&consolidated_build);

    // Consolidated + single_tasks_upsert.
    let variants = update_tasks_variants();
    let variant_report: Vec<serde_json::Value> = variants
        .iter()
        .map(|(name, schema, note)| {
            let raw = serde_json::to_string(schema).unwrap();
            json!({
                "variant": name,
                "bytes": raw.len(),
                "est_tokens": estimate_tokens(&raw),
                "note": note,
            })
        })
        .collect();
    let single_upsert = &variants[3].1;
    let mut consolidated_plus_upsert: Vec<serde_json::Value> = core_build_json.clone();
    consolidated_plus_upsert.push(consolidated_mp.clone());
    consolidated_plus_upsert.push(single_upsert.clone());
    let consolidated_plus_upsert_tok = list_tok(&consolidated_plus_upsert);

    let mut deferred_base = core_build_json.clone();
    deferred_base.push(load_tools_stub_schema());
    let deferred_base_tok = list_tok(&deferred_base);
    let deferred_tasks_tok = json_tok(&tasks_json);
    let deferred_managed_tok = list_tok(&managed_json);

    let compact_build_tok = list_tok(&build_json);
    let ask_tok = list_tok(&ask_json);
    // H8a pre-compression Build baseline (3,607 bytes / 1,203 est. tokens).
    let static_h8a_build_tok = 1203u64;

    let workloads = [
        Workload {
            name: "simple_question",
            turns: 1,
            read_only: true,
            uses_tasks_at: None,
            uses_servers_at: None,
            avg_non_schema_per_turn: 415,
            avg_growth_per_turn: 0,
        },
        Workload {
            name: "read_only_exploration",
            turns: 8,
            read_only: true,
            uses_tasks_at: None,
            uses_servers_at: None,
            avg_non_schema_per_turn: 600,
            avg_growth_per_turn: 350,
        },
        Workload {
            name: "single_file_fix",
            turns: 6,
            read_only: false,
            uses_tasks_at: None,
            uses_servers_at: None,
            avg_non_schema_per_turn: 650,
            avg_growth_per_turn: 400,
        },
        Workload {
            name: "multi_file_refactoring",
            turns: 15,
            read_only: false,
            uses_tasks_at: Some(2),
            uses_servers_at: None,
            avg_non_schema_per_turn: 700,
            avg_growth_per_turn: 450,
        },
        Workload {
            name: "server_debugging",
            turns: 12,
            read_only: false,
            uses_tasks_at: None,
            uses_servers_at: Some(4),
            avg_non_schema_per_turn: 700,
            avg_growth_per_turn: 450,
        },
        Workload {
            name: "extended_session",
            turns: 40,
            read_only: false,
            uses_tasks_at: Some(2),
            uses_servers_at: Some(10),
            avg_non_schema_per_turn: 750,
            avg_growth_per_turn: 300,
        },
    ];

    let strategies = [
        "static_h8a",
        "compact_static_h8c1",
        "profile_specific",
        "deferred_discovery",
        "consolidated_mp",
        "consolidated_mp_plus_upsert",
    ];

    let mut rows = Vec::new();
    for w in &workloads {
        for s in strategies {
            let mut cum_schema = 0u64;
            let mut cum_total = 0u64;
            let mut requests = w.turns;
            let mut invalidations = 0usize;
            let mut tasks_loaded = false;
            let mut servers_loaded = false;
            let mut uncached_total = 0u64;
            let mut prev_prefix = 0u64;

            let mut step_fn = |turn: usize, schema_tok: u64, invalidated: bool| {
                let non_schema =
                    w.avg_non_schema_per_turn + ((turn as u64) * w.avg_growth_per_turn);
                let req_tok = schema_tok + non_schema;
                cum_schema += schema_tok;
                cum_total += req_tok;
                if turn == 0 || invalidated {
                    if invalidated {
                        invalidations += 1;
                    }
                    uncached_total += req_tok;
                } else {
                    let cached = prev_prefix.min(req_tok);
                    uncached_total += req_tok - cached;
                }
                prev_prefix = req_tok;
            };

            for t in 0..w.turns {
                match s {
                    "static_h8a" => step_fn(t, static_h8a_build_tok, false),
                    "compact_static_h8c1" => step_fn(t, compact_build_tok, false),
                    "profile_specific" => {
                        let st = if w.read_only {
                            ask_tok
                        } else {
                            compact_build_tok
                        };
                        step_fn(t, st, false);
                    }
                    "deferred_discovery" => {
                        let mut cur = deferred_base_tok
                            + if tasks_loaded { deferred_tasks_tok } else { 0 }
                            + if servers_loaded {
                                deferred_managed_tok
                            } else {
                                0
                            };
                        let need_tasks = w.uses_tasks_at == Some(t) && !tasks_loaded;
                        let need_servers = w.uses_servers_at == Some(t) && !servers_loaded;
                        if need_tasks {
                            // Discovery round trip before tasks tool becomes available.
                            step_fn(t, cur, false);
                            requests += 1;
                            tasks_loaded = true;
                            cur += deferred_tasks_tok;
                            step_fn(t, cur, true);
                        } else if need_servers {
                            step_fn(t, cur, false);
                            requests += 1;
                            servers_loaded = true;
                            cur += deferred_managed_tok;
                            step_fn(t, cur, true);
                        } else {
                            step_fn(t, cur, false);
                        }
                    }
                    "consolidated_mp" => step_fn(t, consolidated_build_tok, false),
                    "consolidated_mp_plus_upsert" => {
                        step_fn(t, consolidated_plus_upsert_tok, false)
                    }
                    _ => unreachable!(),
                }
            }

            let cached_tok = cum_total.saturating_sub(uncached_total);
            let eff_cost_75 = uncached_total + (cached_tok / 4);
            rows.push(json!({
                "workload": w.name,
                "strategy": s,
                "requests": requests,
                "invalidations": invalidations,
                "cum_schema_est": cum_schema,
                "cum_total_est": cum_total,
                "eff_cost_75_est": eff_cost_75,
            }));
        }
    }

    eprintln!(
        "{}",
        json!({
            "suite": "H8c-schema-strategy-bench",
            "managed_process_consolidation": {
                "four_tools_bytes": managed_4_bytes,
                "four_tools_est_tokens": managed_4_tok,
                "manage_process_bytes": consolidated_mp_bytes,
                "manage_process_est_tokens": consolidated_mp_tok,
                "saved_bytes": managed_4_bytes as isize - consolidated_mp_bytes as isize,
                "saved_est_tokens": managed_4_tok as isize - consolidated_mp_tok as isize,
            },
            "build_est_tokens_by_strategy": {
                "static_h8a": static_h8a_build_tok,
                "compact_static_h8c1": compact_build_tok,
                "profile_specific_ask": ask_tok,
                "deferred_base": deferred_base_tok,
                "consolidated_mp": consolidated_build_tok,
                "consolidated_mp_plus_upsert": consolidated_plus_upsert_tok,
            },
            "update_tasks_variants": variant_report,
            "workloads": rows,
        })
    );

    assert!(consolidated_mp_bytes < managed_4_bytes);
    assert!(consolidated_build_tok < compact_build_tok);
    assert_eq!(rows.len(), workloads.len() * strategies.len());
}
