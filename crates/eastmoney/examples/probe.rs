//! Contract probe: prints raw Eastmoney JSON through the app's HTTP stack.
//!
//! Run with `cargo run -p panban-eastmoney --example eastmoney-probe`.

use panban_eastmoney::{BASE_HIST, BASE_PUSH, EastmoneyClient};

#[tokio::main]
async fn main() {
    let client = EastmoneyClient::new().expect("client");
    let endpoints: [(&str, Vec<(&str, String)>); 3] = [
        (
            "ulist",
            vec![
                ("fltt", "2".into()),
                ("invt", "2".into()),
                (
                    "fields",
                    "f2,f3,f4,f5,f6,f8,f12,f13,f14,f15,f16,f17,f18".into(),
                ),
                ("secids", "1.600519,0.300750".into()),
            ],
        ),
        (
            "trends2",
            vec![
                ("secid", "1.600519".into()),
                ("fields1", "f1,f2,f3,f4,f5,f6".into()),
                ("fields2", "f51,f53,f56,f57,f58".into()),
                ("ndays", "1".into()),
                ("iscr", "0".into()),
                ("iscca", "0".into()),
                ("fltt", "2".into()),
            ],
        ),
        (
            "kline",
            vec![
                ("secid", "1.600519".into()),
                ("fields1", "f1,f2,f3,f4,f5,f6".into()),
                ("fields2", "f51,f52,f53,f54,f55,f56,f57".into()),
                ("klt", "101".into()),
                ("fqt", "1".into()),
                ("beg", "0".into()),
                ("end", "20500101".into()),
                ("lmt", "5".into()),
                ("fltt", "2".into()),
            ],
        ),
    ];

    for (name, params) in endpoints {
        let url = match name {
            "kline" => format!("{BASE_HIST}/api/qt/stock/kline/get"),
            "trends2" => format!("{BASE_PUSH}/api/qt/stock/trends2/get"),
            _ => format!("{BASE_PUSH}/api/qt/ulist.np/get"),
        };
        let result = client.get_json_public(&url, &params).await;
        match result {
            Ok(value) => {
                let text = serde_json::to_string(&value).expect("serializable JSON");
                std::fs::write(format!("/tmp/em_{name}.json"), &text).expect("write probe output");
                println!("{name}: OK ({} bytes)", text.len());
            }
            Err(error) => println!("{name}: {error}"),
        }
    }
}
