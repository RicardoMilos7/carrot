//! Report and compare static LLVM sites without linking, running the application or entering the CPU sampler (PF8).
use crate::profile::Profile;
use carrot_lsp::json::Json;
use carrot_query::package::FeatureRequest;
use std::{collections::BTreeMap, fs, path::Path, process::ExitCode};

// The unavailable backend metrics are deliberately not listed: an absent spill count is never zero.
const FIELDS: [&str; 7] = ["bounds", "overflow", "division", "shift", "other_panics", "checks", "drop_calls"];

fn configuration(profile: &Profile, request: &FeatureRequest) -> Json {
    let mut overrides = BTreeMap::new();
    for p in &profile.packages {
        let (overflow, assertions) = profile.package_flags(&p.package);
        overrides
            .insert(&p.package, Json::obj().with("overflow_checks", overflow).with("debug_assertions", assertions));
    }
    let mut packages = Json::obj();
    for (name, flags) in overrides {
        packages.set(name, flags);
    }
    let mut features = request.items.clone();
    features.sort_unstable();
    features.dedup();
    Json::obj()
        .with(
            "features",
            Json::obj()
                .with("all", request.all_features)
                .with("no_default", request.no_default_features)
                .with("items", Json::Arr(features.into_iter().map(Json::Str).collect())),
        )
        .with("target", carrot_tir::target::current().triple())
        .with("profile", profile.key())
        .with("packages", packages)
}

/// JSON object key order is immaterial: sorting a report for review must not break comparison.
fn same_configuration(a: &Json, b: &Json) -> bool {
    match (a, b) {
        (Json::Obj(x), Json::Obj(y)) => {
            x.len() == y.len()
                && x.iter().all(|(key, value)| {
                    y.iter().any(|(other, other_value)| key == other && same_configuration(value, other_value))
                })
        }
        _ => a == b,
    }
}

/// Inputs are actual saved reports, not a threshold someone hand-calculated. Refuse silent comparisons of
/// unlike pipelines or zero-filled arithmetic on invalid JSON; removed checks have a negative delta.
fn compare(now: &Json, before: &Json) -> Result<(Json, i64), String> {
    if before.get("schema_version").as_u32() != Some(1) || before.get("stage").as_str() != Some("optimized-llvm") {
        return Err("baseline is not a version 1 optimized-LLVM static profile".into());
    }
    if before.get("configuration").is_null()
        || !same_configuration(before.get("configuration"), now.get("configuration"))
    {
        return Err(
            "baseline target, build profile or feature selection differs (or is absent); save a matching --static --json report".into()
        );
    }
    let mut deltas = Json::obj();
    let mut checks = 0;
    for field in FIELDS {
        let count = |j: &Json| {
            j.at(&["total", field])
                .as_u32()
                .map(i64::from)
                .ok_or_else(|| format!("invalid static profile count `{field}`"))
        };
        let d = count(now)? - count(before)?;
        deltas.set(field, d);
        if field == "checks" {
            checks = d;
        }
    }
    Ok((deltas, checks))
}

pub(crate) fn finish(
    path: &Path,
    options: &crate::CompileOptions<'_>,
    json: bool,
    output: Option<&Path>,
    max: Option<u64>,
    baseline: Option<&Path>,
    max_extra: Option<u64>,
) -> Result<ExitCode, String> {
    let mut report = Json::parse(&fs::read_to_string(path).map_err(|e| format!("cannot read static profile: {e}"))?)?;
    report.set("configuration", configuration(&options.profile, &options.features));
    let field =
        |key| report.at(&["total", key]).as_u32().ok_or_else(|| format!("invalid static profile count `{key}`"));
    let checks = field("checks")?;
    let mut human = format!(
        "Static profile: {checks} remaining panic/check sites ({} bounds, {} overflow, {} division, {} shift, {} other); {} drop-glue calls.\n",
        field("bounds")?,
        field("overflow")?,
        field("division")?,
        field("shift")?,
        field("other_panics")?,
        field("drop_calls")?
    );
    let mut increase = 0;
    if let Some(baseline) = baseline {
        if let (Ok(a), Some(b)) = (baseline.canonicalize(), output.and_then(|out| out.canonicalize().ok()))
            && a == b
        {
            return Err("refusing to overwrite the input static profile baseline".into());
        }
        let old =
            fs::read_to_string(baseline).map_err(|e| format!("cannot read baseline `{}`: {e}", baseline.display()))?;
        let (deltas, diff) = compare(&report, &Json::parse(&old)?)?;
        increase = diff;
        human.push_str(&format!("Baseline: {diff:+} remaining panic/check sites.\n"));
        report.set("baseline_delta", deltas);
    }
    let text = if json { format!("{}\n", report.to_text()) } else { human };
    if let Some(out) = output {
        fs::write(out, text).map_err(|e| format!("cannot write `{}`: {e}", out.display()))?;
    } else {
        print!("{text}");
    }
    let mut code = ExitCode::SUCCESS;
    if let Some(max) = max
        && u64::from(checks) > max
    {
        eprintln!("static check budget exceeded: {checks} remaining sites (maximum {max})");
        code = ExitCode::FAILURE;
    }
    if let Some(limit) = max_extra
        && increase > 0
        && increase as u64 > limit
    {
        eprintln!("static check regression: {increase} additional sites (maximum {limit})");
        code = ExitCode::FAILURE;
    }
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(bounds: u32) -> Json {
        let mut total = Json::obj();
        for k in FIELDS {
            total.set(k, if matches!(k, "checks" | "bounds") { bounds } else { 0 });
        }
        Json::obj()
            .with("schema_version", 1)
            .with("stage", "optimized-llvm")
            .with("configuration", configuration(&Profile::dev(), &FeatureRequest::default()))
            .with("total", total)
    }

    #[test]
    fn configuration_ignores_json_key_and_request_order_but_checks_feature_selection() {
        let with = |items: &[&str]| FeatureRequest {
            items: items.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        };
        let one = configuration(&Profile::dev(), &with(&["fast", "cli", "fast"]));
        let mut reordered = configuration(&Profile::dev(), &with(&["cli", "fast"]));
        if let Json::Obj(keys) = &mut reordered {
            keys.reverse();
        }
        assert!(same_configuration(&one, &reordered));
        assert!(!same_configuration(&one, &configuration(&Profile::dev(), &with(&["cli"]))));
        assert!(!same_configuration(
            &one,
            &configuration(&Profile::dev(), &FeatureRequest { no_default_features: true, ..with(&["cli", "fast"]) })
        ));
    }

    #[test]
    fn comparison_is_signed_and_validates_the_pipeline_and_every_counter() {
        let old = sample(10);
        let now = sample(8);
        let (delta, n) = compare(&now, &old).unwrap();
        assert_eq!(n, -2);
        assert_eq!(delta.get("bounds").as_i64(), Some(-2));
        assert_eq!(compare(&old, &now).unwrap().1, 2);
        assert_eq!(compare(&now, &now).unwrap().1, 0);
        let mut mismatched = old.clone();
        mismatched.set("configuration", configuration(&Profile::release(), &FeatureRequest::default()));
        assert!(compare(&now, &mismatched).unwrap_err().contains("feature selection differs"));
        let mut malformed = old;
        malformed.set_at(&["total", "overflow"], Json::Null);
        assert!(compare(&now, &malformed).unwrap_err().contains("overflow"));
        malformed.set("schema_version", 9);
        assert!(compare(&now, &malformed).unwrap_err().contains("version 1"));
    }
}
