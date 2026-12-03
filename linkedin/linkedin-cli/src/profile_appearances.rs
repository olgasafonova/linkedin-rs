//! `profile appearances`: how often your profile appeared across LinkedIn.
//!
//! LinkedIn returns this as UI cards with display text, not as plain
//! numbers. The parser finds the card pieces by their component type
//! (`summary.keyMetrics`, `barChartModule`), not by position, so a card
//! moving or an extra card appearing does not break it.

use serde_json::Value;

use crate::error::CliResult;
use crate::profile::print_json;
use crate::session::load_session_client;

/// One headline number, e.g. "Search appearances: 208".
#[derive(Debug, PartialEq)]
struct Metric {
    label: String,
    value: String,
    change_pct: Option<f64>,
    change_period: Option<String>,
}

/// One bar of "Where you appeared", e.g. "Posts: 95.6%".
#[derive(Debug, PartialEq)]
struct Source {
    label: String,
    share: String,
}

#[derive(Debug, Default, PartialEq)]
struct Appearances {
    period: Option<String>,
    metrics: Vec<Metric>,
    sources: Vec<Source>,
}

pub async fn cmd_profile_appearances(raw_json: bool) -> CliResult<()> {
    let (client, _path) = load_session_client()?;
    let value = client.get_search_appearances().await?;

    if raw_json {
        return print_json(&value);
    }

    let parsed = parse_appearances(&value);
    if parsed.metrics.is_empty() {
        println!("(no appearance numbers in the response; try --json to see what came back)");
        return Ok(());
    }
    print_appearances(&parsed);
    Ok(())
}

fn print_appearances(a: &Appearances) {
    println!("Profile appearances");
    if let Some(period) = &a.period {
        println!("{period}");
    }
    println!("---");
    for m in &a.metrics {
        println!("{}: {}{}", m.label, m.value, change_suffix(m));
    }
    if !a.sources.is_empty() {
        println!();
        println!("Where you appeared:");
        for s in &a.sources {
            println!("  {}: {}", s.label, s.share);
        }
    }
}

fn change_suffix(m: &Metric) -> String {
    match (m.change_pct, &m.change_period) {
        (Some(pct), Some(period)) => format!(" ({pct:+}% {period})"),
        (Some(pct), None) => format!(" ({pct:+}%)"),
        _ => String::new(),
    }
}

fn parse_appearances(value: &Value) -> Appearances {
    let Some(view) = value.pointer("/elements/0") else {
        return Appearances::default();
    };
    let components: Vec<&Value> = cards(view).flat_map(array_items("components")).collect();
    Appearances {
        period: text(view, "subtitle").map(clean_period),
        metrics: components
            .iter()
            .filter_map(|c| c.pointer("/summary/keyMetrics/items")?.as_array())
            .flatten()
            .filter_map(parse_metric)
            .collect(),
        sources: components
            .iter()
            .filter_map(|c| c.pointer("/barChartModule/dataPoints")?.as_array())
            .flatten()
            .filter_map(parse_source)
            .collect(),
    }
}

fn cards(view: &Value) -> impl Iterator<Item = &Value> {
    view.get("sections")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .flat_map(array_items("card"))
}

fn array_items(key: &'static str) -> impl Fn(&Value) -> std::slice::Iter<'_, Value> {
    move |v| {
        v.get(key)
            .and_then(Value::as_array)
            .map(|a| a.iter())
            .unwrap_or_default()
    }
}

fn parse_metric(item: &Value) -> Option<Metric> {
    Some(Metric {
        label: text(item, "description")?.trim().to_string(),
        value: text(item, "title")?.to_string(),
        change_pct: item.get("valuePercentageChange").and_then(Value::as_f64),
        change_period: item
            .get("valuePercentageDescription")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

fn parse_source(point: &Value) -> Option<Source> {
    Some(Source {
        label: text(point, "xLabel")?.to_string(),
        share: text(point, "yFormattedValue")?.to_string(),
    })
}

/// `value[key].text`, LinkedIn's TextViewModel shape.
fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.get("text")?.as_str()
}

/// Drop the trailing "Learn more" link text from the period subtitle.
fn clean_period(s: &str) -> String {
    s.trim()
        .trim_end_matches("Learn more")
        .trim_end()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Trimmed from the live response of 03-12-2026: the card order and the
    /// "who viewed" card are kept so the parser is shown to skip them.
    fn live_shape() -> Value {
        json!({"elements": [{
            "subtitle": {"text": "How often your profile appeared across LinkedIn between November 24 - November 30. Learn more"},
            "sections": [{"card": [
                {"components": [
                    {"summary": {"keyMetrics": {"items": [
                        {"description": {"text": "All appearances "}, "title": {"text": "22,399"},
                         "valuePercentageChange": 10.0, "valuePercentageDescription": "past 7 days"},
                        {"description": {"text": "Search appearances"}, "title": {"text": "208"},
                         "valuePercentageChange": 0.0, "valuePercentageDescription": "past 7 days"}
                    ]}}},
                    {"barChartModule": {"dataPoints": [
                        {"xLabel": {"text": "Posts"}, "yFormattedValue": {"text": "95.6%"}, "yPercent": 0.956},
                        {"xLabel": {"text": "Search"}, "yFormattedValue": {"text": "< 1%"}}
                    ]}}
                ]},
                {"header": {"title": {"text": "See who viewed your profile"}},
                 "components": [{"analyticsObjectList": {"items": []}}]},
                {}
            ]}]
        }]})
    }

    #[test]
    fn parses_metrics_sources_and_period() {
        let a = parse_appearances(&live_shape());
        assert_eq!(
            a.period.as_deref(),
            Some("How often your profile appeared across LinkedIn between November 24 - November 30.")
        );
        assert_eq!(a.metrics.len(), 2);
        assert_eq!(a.metrics[0].label, "All appearances");
        assert_eq!(a.metrics[0].value, "22,399");
        assert_eq!(a.metrics[0].change_pct, Some(10.0));
        assert_eq!(a.metrics[1].label, "Search appearances");
        assert_eq!(a.metrics[1].value, "208");
        assert_eq!(
            a.sources,
            vec![
                Source {
                    label: "Posts".into(),
                    share: "95.6%".into()
                },
                Source {
                    label: "Search".into(),
                    share: "< 1%".into()
                },
            ]
        );
    }

    #[test]
    fn empty_or_unexpected_shapes_parse_to_nothing() {
        for v in [
            json!({}),
            json!({"elements": []}),
            json!({"elements": [{"sections": "x"}]}),
        ] {
            assert_eq!(parse_appearances(&v), Appearances::default(), "{v}");
        }
    }

    #[test]
    fn change_suffix_formats_sign_and_period() {
        let m = |pct, period: Option<&str>| Metric {
            label: String::new(),
            value: String::new(),
            change_pct: pct,
            change_period: period.map(str::to_string),
        };
        assert_eq!(
            change_suffix(&m(Some(10.0), Some("past 7 days"))),
            " (+10% past 7 days)"
        );
        assert_eq!(change_suffix(&m(Some(-2.5), None)), " (-2.5%)");
        assert_eq!(change_suffix(&m(None, Some("past 7 days"))), "");
    }
}
