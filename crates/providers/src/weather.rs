//! Weather provider: fetches current conditions from `wttr.in` (no API key
//! needed) and publishes `weather.state`. Refreshes every 15 minutes.

use crate::publish;
use maple_ipc::Client;
use std::time::Duration;

/// Map a wttr.in weather code to a Material Symbols icon name.
fn icon_for_code(code: &str) -> &'static str {
    match code {
        "113" => "sunny",
        "116" => "partly_cloudy_day",
        "119" | "122" => "cloud",
        "143" | "248" | "260" => "foggy",
        "176" | "263" | "266" | "293" | "296" | "299" | "302" | "305" | "308" => "rainy",
        "179" | "362" | "365" | "374" | "377" => "weather_snowy",
        "182" | "185" | "281" | "284" | "311" | "314" | "317" | "320" | "350" | "356" | "359" => "weather_mix",
        "200" | "386" | "389" | "392" | "395" => "thunderstorm",
        _ => "cloud",
    }
}

/// Fetch `https://wttr.in/<city>?format=j1` and extract temp + weather code.
fn fetch_weather(city: &str) -> Option<(String, String)> {
    let url = format!("https://wttr.in/{city}?format=j1");
    let mut resp = ureq::get(&url)
        .header("User-Agent", "maple-shell-weather")
        .call()
        .ok()?;
    let text = resp.body_mut().read_to_string().ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let current = &v["current_condition"][0];
    let temp_c = current["temp_C"].as_str().unwrap_or("--");
    let code = current["weatherCode"].as_str().unwrap_or("113");
    Some((format!("{temp_c}°"), icon_for_code(code).to_string()))
}

pub fn run() {
    let mut client: Option<Client> = Client::connect_default().ok();
    let city = std::env::var("MAPLE_WEATHER_CITY").unwrap_or_else(|_| "Cuenca,EC".into());

    loop {
        match fetch_weather(&city) {
            Some((temp, icon)) => {
                publish(
                    &mut client,
                    "weather.state",
                    serde_json::json!({
                        "city": city,
                        "temp": temp,
                        "icon": icon,
                    }),
                );
            }
            None => {
                publish(
                    &mut client,
                    "weather.state",
                    serde_json::json!({
                        "city": city,
                        "temp": "--°",
                        "icon": "cloud_off",
                    }),
                );
            }
        }
        std::thread::sleep(Duration::from_secs(900));
    }
}
