use saphyr::{LoadableYamlNode, Scalar, Yaml};
use serde_json::{Value, json};

fn scalar(text: &str, plain: bool, anchor: usize) -> String {
    let text = if plain && text == "~" { "" } else { text };
    let quoted = json!(text).to_string();
    let style = if plain { ':' } else { '"' };
    format!("=VAL &{anchor} {style}{}", &quoted[1..quoted.len() - 1])
}

fn ryl(yaml: &str) -> Option<Vec<String>> {
    use ryl_yaml_parser::{Event, Options, Parser, ScalarStyle};
    let mut options = Options::default();
    options.strict_indentation = true;
    let mut events = vec![];
    for event in Parser::new_from_str_with_options(yaml, options) {
        events.push(match event.ok()?.0 {
            Event::DocumentStart(..) => "+DOC".into(),
            Event::MappingStart(_, anchor, _) => format!("+MAP &{anchor}"),
            Event::MappingEnd => "-MAP".into(),
            Event::SequenceStart(_, anchor, _) => format!("+SEQ &{anchor}"),
            Event::SequenceEnd => "-SEQ".into(),
            Event::Scalar(text, style, anchor, _) => {
                scalar(&text, style == ScalarStyle::Plain, anchor)
            }
            Event::Alias(anchor) => format!("=ALI *{anchor}"),
            _ => continue,
        });
    }
    Some(events)
}

fn granit(yaml: &str) -> Option<Vec<String>> {
    use granit_parser::{Event, Parser, ScalarStyle};
    let mut events = vec![];
    for event in Parser::new_from_str(yaml) {
        events.push(match event.ok()?.0 {
            Event::DocumentStart { .. } => "+DOC".into(),
            Event::MappingStart { anchor_id, .. } => format!("+MAP &{anchor_id}"),
            Event::MappingEnd { .. } => "-MAP".into(),
            Event::SequenceStart { anchor_id, .. } => format!("+SEQ &{anchor_id}"),
            Event::SequenceEnd { .. } => "-SEQ".into(),
            Event::Scalar {
                value,
                style,
                anchor_id,
                ..
            } => scalar(
                &value,
                matches!(style, ScalarStyle::Plain { .. }),
                anchor_id,
            ),
            Event::Alias { anchor_id, .. } => format!("=ALI *{anchor_id}"),
            _ => continue,
        });
    }
    Some(events)
}

fn typed(node: &Yaml) -> Value {
    match node {
        Yaml::Value(Scalar::Null) => Value::Null,
        Yaml::Value(Scalar::Boolean(value)) => json!(value),
        Yaml::Value(Scalar::Integer(value)) => json!(value),
        Yaml::Value(Scalar::FloatingPoint(value)) => json!(format!("!float {value}")),
        Yaml::Value(Scalar::String(value)) => json!(value),
        Yaml::Sequence(items) => items.iter().map(typed).collect(),
        Yaml::Mapping(entries) => entries
            .iter()
            .map(|(key, value)| {
                (key.as_str().unwrap_or("null").to_owned(), typed(value))
            })
            .collect::<serde_json::Map<_, _>>()
            .into(),
        Yaml::Tagged(_, inner) => typed(inner),
        other => json!(format!("{other:?}")),
    }
}

fn saphyr(yaml: &str) -> Option<Vec<Value>> {
    Some(Yaml::load_from_str(yaml).ok()?.iter().map(typed).collect())
}

fn main() -> serde_json::Result<()> {
    let cases: Vec<String> = serde_json::from_reader(std::io::stdin())?;
    let results: Vec<_> = cases
        .iter()
        .map(|yaml| json!({"ryl": ryl(yaml), "granit-parser": granit(yaml), "saphyr": saphyr(yaml)}))
        .collect();
    serde_json::to_writer(std::io::stdout(), &results)
}
