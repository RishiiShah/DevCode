// Host-only broker. No credentials or network access in the evaluated containers.
use devcode::{config::provider_from_preset, credentials::ProviderAuth};
use serde_json::{json, Value};
use std::{
    io::{self, BufRead},
    time::{Duration, Instant},
};
fn main() {
    let auth =
        ProviderAuth::new(&provider_from_preset("nim").unwrap()).expect("NIM login required");
    let client = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(Duration::from_secs(100))
        .build();
    let gap = Duration::from_millis(2050);
    let mut last = Instant::now() - gap;
    for line in io::stdin().lock().lines().take(750) {
        let mut body: Value = serde_json::from_str(&line.unwrap()).unwrap();
        body["model"] = json!("nvidia/nemotron-3.5-super-vl-120b-a12b");
        body["stream"] = json!(false);
        body["max_tokens"] = json!(4096);
        body["temperature"] = json!(0.2);
        body["chat_template_kwargs"] = json!({"enable_thinking":false});
        for retry in 0..=5 {
            std::thread::sleep(gap.saturating_sub(last.elapsed()));
            last = Instant::now();
            let result = client
                .post("https://integrate.api.nvidia.com/v1/chat/completions")
                .set(
                    "Authorization",
                    &format!("Bearer {}", auth.current().unwrap().secret),
                )
                .send_json(&body);
            match result {
                Ok(r) => {
                    let v: Value = r.into_json().unwrap();
                    if v.get("error").is_some() {
                        println!("{}", json!({"stop":"provider error"}));
                        break;
                    }
                    println!("{v}");
                    break;
                }
                Err(ureq::Error::Status(code, r)) => {
                    let msg = r.into_string().unwrap_or_default().to_lowercase();
                    let quota = ["quota", "credit", "billing", "payment"]
                        .iter()
                        .any(|s| msg.contains(s));
                    if !quota && matches!(code, 502..=504) && retry < 5 {
                        eprintln!("NIM {code}, backing off");
                        std::thread::sleep(Duration::from_secs(5 << retry.min(3)));
                        continue;
                    }
                    println!("{}", json!({"stop":code,"quota":quota}));
                    break;
                }
                Err(ureq::Error::Transport(e)) => {
                    println!("{}", json!({"stop":format!("{:?}",e.kind())}));
                    break;
                }
            }
        }
    }
}
