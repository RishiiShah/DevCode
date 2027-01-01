use devcode::agent::Tool;
use devcode::discipline::compaction::estimate_tokens;
use devcode::tools::grep::grep_search;
use serde_json::json;
use std::fs;
use std::path::Path;

fn write(root: &Path, rel: &str, body: &str) {
    let full = root.join(rel);
    fs::create_dir_all(full.parent().unwrap()).unwrap();
    fs::write(full, body).unwrap();
}

fn seed_polyglot_monorepo(root: &Path) {
    // 1. Ambiguous symbols (competing definitions)
    write(
        root,
        "src/auth.rs",
        "pub fn verify(tok: &str) -> bool { !tok.is_empty() }\n",
    );
    write(
        root,
        "src/crypto.rs",
        "pub fn verify(sig: &[u8], msg: &[u8]) -> bool { !sig.is_empty() && !msg.is_empty() }\n",
    );
    write(root, "src/parser.rs", "pub fn parse(input: &str) -> Result<(), ()> { if input.is_empty() { Err(()) } else { Ok(()) } }\n");
    write(
        root,
        "src/config.rs",
        "pub fn parse(raw: &str) -> usize { raw.len() }\n",
    );
    write(
        root,
        "src/http.rs",
        "pub fn send(body: &str) -> usize { body.len() }\n",
    );
    write(
        root,
        "src/mailer.rs",
        "pub fn send(to: &str, msg: &str) -> bool { !to.is_empty() && !msg.is_empty() }\n",
    );

    // 2. Dependencies (indirect references)
    write(
        root,
        "src/billing/ledger.rs",
        "pub fn post_entry(amount: i64) -> i64 { amount }\n",
    );
    write(
        root,
        "src/billing/invoice.rs",
        "use crate::billing::ledger::post_entry;\npub fn bill(a: i64) -> i64 { post_entry(a) }\n",
    );
    write(
        root,
        "src/billing/checkout.rs",
        "use crate::billing::invoice::bill;\npub fn finalize_order(a: i64) -> i64 { bill(a) }\n",
    );
    write(
        root,
        "src/audit/sink.rs",
        "pub fn record_event(name: &str) -> usize { name.len() }\n",
    );
    write(root, "src/audit/bridge.rs", "use crate::audit::sink::record_event;\npub fn emit_audit(n: &str) -> usize { record_event(n) }\n");

    // 3. Re-exports & aliases
    write(root, "src/types/id.rs", "pub struct OrderId(pub u64);\n");
    write(
        root,
        "src/types/mod.rs",
        "pub use self::id::OrderId as PublicOrderId;\n",
    );
    write(
        root,
        "src/errors/core.rs",
        "pub enum CoreFault { Timeout }\n",
    );
    write(
        root,
        "src/errors/mod.rs",
        "pub use self::core::CoreFault as AppError;\n",
    );
    write(root, "src/net/client.rs", "pub struct WireClient;\n");
    write(
        root,
        "src/lib.rs",
        "pub use crate::net::client::WireClient as HttpClient;\n",
    );

    // 4. Monorepo (identical names across packages)
    write(
        root,
        "packages/api/src/handler.rs",
        "pub fn handle_request() -> &'static str { \"api\" }\n",
    );
    write(
        root,
        "packages/worker/src/handler.rs",
        "pub fn handle_request() -> &'static str { \"worker\" }\n",
    );
    write(
        root,
        "packages/cli/src/handler.rs",
        "pub fn handle_request() -> &'static str { \"cli\" }\n",
    );
    write(
        root,
        "packages/api/src/store.rs",
        "pub fn save_record(id: u64) -> bool { id > 0 }\n",
    );
    write(
        root,
        "packages/worker/src/store.rs",
        "pub fn save_record(id: u64) -> bool { id > 1 }\n",
    );

    // 5. Large files with localized implementation details
    write(
        root,
        "src/monolith_a.rs",
        &format!(
            "{}pub fn localized_tax_rounding(c: u64) -> u64 {{ (c + 5) / 10 }}\n{}",
            "// boilerplate line\n".repeat(180),
            "// trailing line\n".repeat(180)
        ),
    );
    write(
        root,
        "src/monolith_b.rs",
        &format!(
            "{}pub fn localized_retry_jitter(attempt: u32) -> u64 {{ 100 << attempt }}\n{}",
            "// filler line\n".repeat(200),
            "// tail\n".repeat(200)
        ),
    );
    write(
        root,
        "src/monolith_c.rs",
        &format!(
            "{}pub fn localized_token_budget(n: usize) -> usize {{ n * 4 }}\n{}",
            "// noise\n".repeat(150),
            "// end\n".repeat(150)
        ),
    );

    // 6. Polyglot (.py, .ts, .go)
    write(
        root,
        "scripts/migrate.py",
        "def run_migration(dry_run: bool) -> int:\n    return 0\n",
    );
    write(root, "web/client.ts", "export function fetchOrders(id: string): Promise<string> { return Promise.resolve(id); }\n");
    write(
        root,
        "services/metrics.go",
        "package metrics\nfunc FlushCounters(batch int) int { return batch }\n",
    );

    // 7. Configuration
    write(
        root,
        "config/feature_flags.toml",
        "enable_fast_checkout = true\nmax_retries = 3\n",
    );
    write(
        root,
        "config/defaults.json",
        r#"{"timeout_seconds": 30, "cache_ttl_secs": 300}"#,
    );
    write(
        root,
        "config/env.example",
        "DEVCODE_CREDENTIALS_STORE=file\n",
    );

    // 8. Noise (generated files, fixtures, docs)
    write(
        root,
        "docs/guide.md",
        "verify parse send handle_request digest\n",
    );
    write(
        root,
        "tests/fixtures/sample.rs",
        "// fixture verify parse\nfn dummy() {}\n",
    );
    write(
        root,
        "tests/auth_test.rs",
        "#[test]\nfn verify() { assert!(true); }\n",
    );
    write(
        root,
        "generated/schema.rs",
        "// generated token_budget retry_jitter\n",
    );

    // 9. Deep retrieval noise (>6 files mentioning target word in comments before real definition)
    for i in 0..8 {
        write(
            root,
            &format!("docs/notes_{i:02}.md"),
            "deep_sentinel mentioned only in documentation note\n",
        );
    }
    write(
        root,
        "src/kernel/deep_engine.rs",
        "pub fn deep_sentinel() -> u64 { 99 }\n",
    );
    for i in 0..7 {
        write(
            root,
            &format!("tests/noise_{i:02}_test.rs"),
            "// cache_evictor mentioned in test comment\n#[test] fn t() {}\n",
        );
    }
    write(
        root,
        "src/cache/evictor.rs",
        "pub fn cache_evictor(cap: usize) -> usize { cap }\n",
    );
    for i in 0..6 {
        write(
            root,
            &format!("examples/demo_{i:02}.rs"),
            "// shard_rebalance example stub\nfn main() {}\n",
        );
    }
    write(
        root,
        "src/cluster/rebalance.rs",
        "pub fn shard_rebalance(n: usize) -> usize { n }\n",
    );
}

fn ranked_files(out: &str) -> Vec<String> {
    let mut files = Vec::new();
    for line in out.lines() {
        if let Some((path, _)) = line.split_once(':') {
            let p = path.trim().replace('\\', "/");
            if !p.is_empty() && !p.starts_with('[') && !files.contains(&p) {
                files.push(p);
            }
        }
    }
    files
}

fn dcg_at_5(ranked: &[String], relevant: &[&str]) -> f64 {
    ranked
        .iter()
        .take(5)
        .enumerate()
        .map(|(i, f)| {
            if relevant.contains(&f.as_str()) {
                1.0 / ((i + 2) as f64).log2()
            } else {
                0.0
            }
        })
        .sum()
}

fn idcg_at_5(num_relevant: usize) -> f64 {
    (0..num_relevant.min(5))
        .map(|i| 1.0 / ((i + 2) as f64).log2())
        .sum()
}

#[test]
fn h5g_retrieval_intelligence_30_queries() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    seed_polyglot_monorepo(root);

    // 30 queries: 10 categories × 3 queries each
    let queries: &[(&str, &str, &[&str])] = &[
        // 1. Ambiguous symbols
        ("ambiguous", "fn verify", &["src/auth.rs", "src/crypto.rs"]),
        ("ambiguous", "fn parse", &["src/parser.rs", "src/config.rs"]),
        ("ambiguous", "fn send", &["src/http.rs", "src/mailer.rs"]),
        // 2. Dependencies
        (
            "dependencies",
            "post_entry",
            &["src/billing/ledger.rs", "src/billing/invoice.rs"],
        ),
        (
            "dependencies",
            "finalize_order",
            &["src/billing/checkout.rs"],
        ),
        (
            "dependencies",
            "record_event",
            &["src/audit/sink.rs", "src/audit/bridge.rs"],
        ),
        // 3. Re-exports
        ("reexports", "PublicOrderId", &["src/types/mod.rs"]),
        ("reexports", "AppError", &["src/errors/mod.rs"]),
        ("reexports", "HttpClient", &["src/lib.rs"]),
        // 4. Monorepos
        (
            "monorepo",
            "handle_request",
            &[
                "packages/api/src/handler.rs",
                "packages/worker/src/handler.rs",
                "packages/cli/src/handler.rs",
            ],
        ),
        (
            "monorepo",
            "save_record",
            &["packages/api/src/store.rs", "packages/worker/src/store.rs"],
        ),
        (
            "monorepo",
            "packages/worker/src/handler",
            &["packages/worker/src/handler.rs"],
        ), // intentional path-like query (failure preserved as evidence)
        // 5. Large files
        (
            "large_files",
            "localized_tax_rounding",
            &["src/monolith_a.rs"],
        ),
        (
            "large_files",
            "localized_retry_jitter",
            &["src/monolith_b.rs"],
        ),
        (
            "large_files",
            "localized_token_budget",
            &["src/monolith_c.rs"],
        ),
        // 6. Polyglot
        ("polyglot", "run_migration", &["scripts/migrate.py"]),
        ("polyglot", "fetchOrders", &["web/client.ts"]),
        ("polyglot", "FlushCounters", &["services/metrics.go"]),
        // 7. Configuration
        (
            "configuration",
            "enable_fast_checkout",
            &["config/feature_flags.toml"],
        ),
        ("configuration", "cache_ttl_secs", &["config/defaults.json"]),
        (
            "configuration",
            "DEVCODE_CREDENTIALS_STORE",
            &["config/env.example"],
        ),
        // 8. Noise
        ("noise", "fn verify", &["src/auth.rs", "src/crypto.rs"]),
        ("noise", "retry_jitter", &["src/monolith_b.rs"]),
        ("noise", "token_budget", &["src/monolith_c.rs"]),
        // 9. Semantic discovery (no exact identifier — natural-language words)
        (
            "semantic",
            "tax rounding calculation",
            &["src/monolith_a.rs"],
        ),
        ("semantic", "retry backoff jitter", &["src/monolith_b.rs"]),
        (
            "semantic",
            "flush metrics counters",
            &["services/metrics.go"],
        ),
        // 10. Deep retrieval (competing noise files)
        (
            "deep_retrieval",
            "deep_sentinel",
            &["src/kernel/deep_engine.rs"],
        ),
        ("deep_retrieval", "cache_evictor", &["src/cache/evictor.rs"]),
        (
            "deep_retrieval",
            "shard_rebalance",
            &["src/cluster/rebalance.rs"],
        ),
    ];
    assert_eq!(queries.len(), 30);

    #[derive(Default)]
    struct CatStats {
        n: usize,
        r1: f64,
        r5: f64,
        r10: f64,
        p5_fixed: f64,
        p_ret: f64,
        mrr: f64,
        ndcg5: f64,
        tokens: u64,
        relevant_hits: usize,
        zero_results: usize,
    }

    let mut cats: std::collections::BTreeMap<&str, CatStats> = std::collections::BTreeMap::new();
    let mut totals = CatStats::default();
    let mut failures = Vec::new();

    for &(cat, query, relevant) in queries {
        let out = grep_search(root, query, None, Some(10)).unwrap();
        let tok = estimate_tokens(&out);
        let ranked = if out.contains("No matches found.") {
            Vec::new()
        } else {
            ranked_files(&out)
        };
        let top1: Vec<&str> = ranked.iter().take(1).map(String::as_str).collect();
        let top5: Vec<&str> = ranked.iter().take(5).map(String::as_str).collect();
        let top10: Vec<&str> = ranked.iter().take(10).map(String::as_str).collect();
        let h1 = relevant.iter().filter(|r| top1.contains(*r)).count();
        let h5 = relevant.iter().filter(|r| top5.contains(*r)).count();
        let h10 = relevant.iter().filter(|r| top10.contains(*r)).count();
        let r1 = h1 as f64 / relevant.len() as f64;
        let r5 = h5 as f64 / relevant.len() as f64;
        let r10 = h10 as f64 / relevant.len() as f64;
        let p5_fixed = h5 as f64 / 5.0;
        let p_ret = if top5.is_empty() {
            0.0
        } else {
            h5 as f64 / top5.len() as f64
        };
        let mrr = top10
            .iter()
            .position(|f| relevant.contains(f))
            .map_or(0.0, |pos| 1.0 / (pos as f64 + 1.0));
        let idcg = idcg_at_5(relevant.len());
        let ndcg5 = if idcg > 0.0 {
            dcg_at_5(&ranked, relevant) / idcg
        } else {
            0.0
        };
        let is_zero = usize::from(ranked.is_empty());
        if h5 == 0 {
            failures.push(json!({"category": cat, "query": query, "returned": top5}));
        }

        for s in [cats.entry(cat).or_default(), &mut totals] {
            s.n += 1;
            s.r1 += r1;
            s.r5 += r5;
            s.r10 += r10;
            s.p5_fixed += p5_fixed;
            s.p_ret += p_ret;
            s.mrr += mrr;
            s.ndcg5 += ndcg5;
            s.tokens += tok;
            s.relevant_hits += h5;
            s.zero_results += is_zero;
        }
    }

    let round3 = |x: f64| (x * 1000.0).round() / 1000.0;
    let per_cat: Vec<serde_json::Value> = cats
        .iter()
        .map(|(cat, s)| {
            let n = s.n as f64;
            json!({
                "category": cat,
                "queries": s.n,
                "recall_at_1": round3(s.r1 / n),
                "recall_at_5": round3(s.r5 / n),
                "recall_at_10": round3(s.r10 / n),
                "precision_at_5_fixed": round3(s.p5_fixed / n),
                "precision_of_returned": round3(s.p_ret / n),
                "mrr": round3(s.mrr / n),
                "ndcg_at_5": round3(s.ndcg5 / n),
                "zero_results": s.zero_results,
            })
        })
        .collect();
    let n = totals.n as f64;
    let tok_per_rel = if totals.relevant_hits > 0 {
        totals.tokens as f64 / totals.relevant_hits as f64
    } else {
        0.0
    };
    eprintln!(
        "{}",
        json!({
            "suite": "H5g-retrieval-30",
            "queries": totals.n,
            "recall_at_1": round3(totals.r1 / n),
            "recall_at_5": round3(totals.r5 / n),
            "recall_at_10": round3(totals.r10 / n),
            "precision_at_5_fixed": round3(totals.p5_fixed / n),
            "precision_of_returned": round3(totals.p_ret / n),
            "mrr": round3(totals.mrr / n),
            "ndcg_at_5": round3(totals.ndcg5 / n),
            "tokens_per_relevant": round3(tok_per_rel),
            "zero_result_queries": totals.zero_results,
            "failures": failures,
            "per_category": per_cat,
        })
    );
}

#[test]
fn h6c_path_and_multitoken_challenge_regressions() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    seed_polyglot_monorepo(root);

    // H6a: partial path, extensionless, Windows separator, negative query.
    let p1 = grep_search(root, "packages/worker/src/handler", None, Some(5)).unwrap();
    assert!(
        p1.contains("packages/worker/src/handler.rs"),
        "partial path: {p1}"
    );

    let p2 = grep_search(root, r"packages\api\src\store", None, Some(5)).unwrap();
    assert!(
        p2.contains("packages/api/src/store.rs"),
        "windows sep path: {p2}"
    );

    // H6b: multi-token natural-language queries with no exact identifier.
    let m1 = grep_search(root, "tax rounding", None, Some(5)).unwrap();
    assert!(
        m1.contains("src/monolith_a.rs"),
        "multi-token tax rounding: {m1}"
    );

    let m2 = grep_search(root, "retry jitter", None, Some(5)).unwrap();
    assert!(
        m2.contains("src/monolith_b.rs"),
        "multi-token retry jitter: {m2}"
    );

    let m3 = grep_search(root, "flush metrics counters", None, Some(5)).unwrap();
    assert!(
        m3.contains("services/metrics.go"),
        "multi-token camelCase/path: {m3}"
    );

    // Negative queries must stay empty.
    let neg1 = grep_search(root, "nonexistent_xyz_999", None, Some(5)).unwrap();
    assert_eq!(neg1, "No matches found.");
    let neg2 = grep_search(root, "quantum banana teleportation", None, Some(5)).unwrap();
    assert_eq!(neg2, "No matches found.");

    // Regex compatibility: invalid escape with no matching path still returns Regex error.
    let bad = grep_search(root, r"no\such\path", None, Some(5));
    assert!(bad.is_err(), "non-matching invalid regex must error");

    // Symbol mode must not fall back to path matching.
    let sym = devcode::tools::GrepTool {
        root: root.to_path_buf(),
    }
    .execute(r#"{"pattern":"packages/worker/src/handler","mode":"symbol","max_results":5}"#)
    .unwrap();
    assert_eq!(sym, "No matches found.");
}

// --- H6c: Held-out 30-query benchmark on an unfamiliar fixture ---

fn seed_held_out_repo(root: &Path) {
    write(
        root,
        "warehouse/inventory.rs",
        "pub fn reserve_stock(sku: &str, qty: u32) -> bool { !sku.is_empty() && qty > 0 }\n",
    );
    write(root, "warehouse/restock.rs", "use crate::warehouse::inventory::reserve_stock;\npub fn replenish(sku: &str) -> bool { reserve_stock(sku, 10) }\n");
    write(root, "shipping/carrier.rs", "pub fn quote_rate(weight_grams: u64, zone: &str) -> u64 { weight_grams / 10 + zone.len() as u64 }\n");
    write(root, "shipping/label.rs", "pub struct ShippingLabel { pub tracking: String }\npub fn print_label(t: &str) -> ShippingLabel { ShippingLabel { tracking: t.into() } }\n");
    write(
        root,
        "scheduler/cron.rs",
        "pub fn next_run_epoch(interval_secs: u64, now: u64) -> u64 { now + interval_secs }\n",
    );
    write(root, "scheduler/queue.rs", "pub fn enqueue_job(name: &str, delay_ms: u64) -> bool { !name.is_empty() && delay_ms < 60_000 }\n");
    write(root, "notify/email.py", "def dispatch_email(recipient: str, subject: str) -> bool:\n    return bool(recipient and subject)\n");
    write(root, "notify/sms.py", "def send_sms_alert(phone: str, body: str) -> bool:\n    return len(phone) >= 10 and bool(body)\n");
    write(root, "frontend/cart.ts", "export function computeSubtotal(prices: number[]): number { return prices.reduce((a, b) => a + b, 0); }\n");
    write(root, "frontend/coupon.ts", "export function validateCouponCode(code: string): boolean { return code.startsWith('SAVE'); }\n");
    write(root, "edge/limiter.go", "package edge\nfunc AllowRequest(bucket string, tokens int) bool { return tokens > 0 && bucket != \"\" }\n");
    write(
        root,
        "ops/alerts.yaml",
        "high_latency_ms: 500\nerror_rate_threshold: 0.02\n",
    );
    write(
        root,
        "ops/regions.toml",
        "primary = \"us-east-1\"\nfallback = \"eu-west-1\"\n",
    );
    write(
        root,
        "ops/ports.json",
        "{\"grpc_port\": 50051, \"health_port\": 8081}\n",
    );
    write(
        root,
        "warehouse/mod.rs",
        "pub use self::inventory::reserve_stock as allocate_units;\n",
    );
    write(
        root,
        "tests/inventory_test.rs",
        "#[test]\nfn reserve_stock_smoke() { /* reserve_stock misleading test */ }\n",
    );
    write(
        root,
        "docs/shipping.md",
        "quote_rate and print_label are documented here.\n",
    );
}

#[test]
fn h6c_held_out_30_queries() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    seed_held_out_repo(root);

    let queries: &[(&str, &str, &[&str])] = &[
        // Partial paths & Windows separators (6)
        ("path", "warehouse/inventory", &["warehouse/inventory.rs"]),
        ("path", "shipping/carrier", &["shipping/carrier.rs"]),
        ("path", r"scheduler\queue", &["scheduler/queue.rs"]),
        ("path", "notify/email", &["notify/email.py"]),
        ("path", "frontend/cart", &["frontend/cart.ts"]),
        ("path", "ops/regions", &["ops/regions.toml"]),
        // Natural-language / multi-token concepts (6)
        ("nl", "reserve stock", &["warehouse/inventory.rs"]),
        ("nl", "quote rate weight", &["shipping/carrier.rs"]),
        ("nl", "dispatch email recipient", &["notify/email.py"]),
        ("nl", "compute subtotal prices", &["frontend/cart.ts"]),
        ("nl", "validate coupon code", &["frontend/coupon.ts"]),
        ("nl", "allow request bucket", &["edge/limiter.go"]),
        // Cross-file relationships & aliases (6)
        ("xref", "replenish", &["warehouse/restock.rs"]),
        ("xref", "allocate_units", &["warehouse/mod.rs"]),
        ("xref", "ShippingLabel", &["shipping/label.rs"]),
        ("xref", "next_run_epoch", &["scheduler/cron.rs"]),
        ("xref", "enqueue_job", &["scheduler/queue.rs"]),
        ("xref", "send_sms_alert", &["notify/sms.py"]),
        // Config & misleading noise (6)
        ("config", "high_latency_ms", &["ops/alerts.yaml"]),
        ("config", "error_rate_threshold", &["ops/alerts.yaml"]),
        ("config", "grpc_port", &["ops/ports.json"]),
        ("config", "health_port", &["ops/ports.json"]),
        ("noise", "fn reserve_stock", &["warehouse/inventory.rs"]),
        ("noise", "fn quote_rate", &["shipping/carrier.rs"]),
        // Negative queries (must return 0 hits) (6)
        ("negative", "nonexistent_symbol_alpha", &[]),
        ("negative", "missing_handler_omega", &[]),
        ("negative", "phantom_billing_engine", &[]),
        ("negative", "unicorn galaxy toaster", &[]),
        ("negative", "cobalt submarine waffle", &[]),
        ("negative", "zzzz_no_such_entry_999", &[]),
    ];
    assert_eq!(queries.len(), 30);

    let mut pos_total = 0usize;
    let mut r5_sum = 0.0f64;
    let mut mrr_sum = 0.0f64;
    let mut p_ret_sum = 0.0f64;
    let mut neg_total = 0usize;
    let mut neg_fp = 0usize;
    let mut failures = Vec::new();

    for &(cat, query, relevant) in queries {
        let out = grep_search(root, query, None, Some(5)).unwrap();
        let ranked = if out.contains("No matches found.") {
            Vec::new()
        } else {
            ranked_files(&out)
        };
        if relevant.is_empty() {
            neg_total += 1;
            if !ranked.is_empty() {
                neg_fp += 1;
                failures.push(json!({"cat": cat, "query": query, "fp": ranked}));
            }
            continue;
        }
        pos_total += 1;
        let top5: Vec<&str> = ranked.iter().take(5).map(String::as_str).collect();
        let hits = relevant.iter().filter(|r| top5.contains(*r)).count();
        r5_sum += hits as f64 / relevant.len() as f64;
        if !top5.is_empty() {
            p_ret_sum += hits as f64 / top5.len() as f64;
        }
        if let Some(pos) = top5.iter().position(|f| relevant.contains(f)) {
            mrr_sum += 1.0 / (pos as f64 + 1.0);
        }
        if hits == 0 {
            failures.push(json!({"cat": cat, "query": query, "returned": top5}));
        }
    }

    let n = pos_total as f64;
    let round3 = |x: f64| (x * 1000.0).round() / 1000.0;
    eprintln!(
        "{}",
        json!({
            "suite": "H6c-held-out-30",
            "positive_queries": pos_total,
            "negative_queries": neg_total,
            "negative_false_positives": neg_fp,
            "recall_at_5": round3(r5_sum / n),
            "precision_of_returned": round3(p_ret_sum / n),
            "mrr": round3(mrr_sum / n),
            "failures": failures,
        })
    );
    assert_eq!(
        neg_fp, 0,
        "negative queries produced false positives: {failures:?}"
    );
    assert!(
        r5_sum / n >= 0.95,
        "held-out Recall@5 below 0.95: {failures:?}"
    );
}
