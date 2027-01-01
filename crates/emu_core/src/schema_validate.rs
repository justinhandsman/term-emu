//! Lightweight 100% offline JSON Schema validator for schema-validated subagent outputs
//! and structured tool parameter checking.

use serde_json::Value;

pub fn validate_json_schema(schema: &Value, instance: &Value) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();
    validate_at(schema, instance, "$", &mut errors);
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn validate_at(schema: &Value, val: &Value, path: &str, errors: &mut Vec<String>) {
    let Some(obj) = schema.as_object() else {
        return;
    };

    if let Some(const_val) = obj.get("const")
        && val != const_val
    {
        errors.push(format!("{path}: expected constant {const_val}, got {val}"));
    }

    if let Some(enum_vals) = obj.get("enum").and_then(|v| v.as_array())
        && !enum_vals.iter().any(|e| e == val)
    {
        errors.push(format!("{path}: value {val} is not in enum"));
    }

    if let Some(expected_type) = obj.get("type") {
        let types: Vec<&str> = match expected_type {
            Value::String(s) => vec![s.as_str()],
            Value::Array(arr) => arr.iter().filter_map(|v| v.as_str()).collect(),
            _ => Vec::new(),
        };
        if !types.is_empty() && !types.iter().any(|t| matches_type(t, val)) {
            errors.push(format!("{path}: expected type {:?}, got {val}", types));
            return;
        }
    }

    if let Some(any_of) = obj.get("anyOf").and_then(|v| v.as_array()) {
        let ok = any_of.iter().any(|sub| {
            let mut sub_err = Vec::new();
            validate_at(sub, val, path, &mut sub_err);
            sub_err.is_empty()
        });
        if !ok {
            errors.push(format!("{path}: value did not satisfy anyOf"));
        }
    }

    if let Some(one_of) = obj.get("oneOf").and_then(|v| v.as_array()) {
        let matches = one_of
            .iter()
            .filter(|sub| {
                let mut sub_err = Vec::new();
                validate_at(sub, val, path, &mut sub_err);
                sub_err.is_empty()
            })
            .count();
        if matches != 1 {
            errors.push(format!("{path}: value matched {matches} branches of oneOf (expected 1)"));
        }
    }

    match val {
        Value::String(s) => {
            if let Some(min) = obj.get("minLength").and_then(|v| v.as_u64())
                && (s.chars().count() as u64) < min
            {
                errors.push(format!("{path}: string shorter than minLength {min}"));
            }
            if let Some(max) = obj.get("maxLength").and_then(|v| v.as_u64())
                && (s.chars().count() as u64) > max
            {
                errors.push(format!("{path}: string longer than maxLength {max}"));
            }
            if let Some(pat) = obj.get("pattern").and_then(|v| v.as_str())
                && let Ok(re) = regex::Regex::new(pat)
                && !re.is_match(s)
            {
                errors.push(format!("{path}: string does not match pattern `{pat}`"));
            }
        }
        Value::Number(n) => {
            if let Some(f) = n.as_f64() {
                if let Some(min) = obj.get("minimum").and_then(|v| v.as_f64())
                    && f < min
                {
                    errors.push(format!("{path}: {f} < minimum {min}"));
                }
                if let Some(max) = obj.get("maximum").and_then(|v| v.as_f64())
                    && f > max
                {
                    errors.push(format!("{path}: {f} > maximum {max}"));
                }
            }
        }
        Value::Array(arr) => {
            if let Some(min) = obj.get("minItems").and_then(|v| v.as_u64())
                && (arr.len() as u64) < min
            {
                errors.push(format!("{path}: array has fewer than {min} items"));
            }
            if let Some(item_schema) = obj.get("items") {
                for (i, item) in arr.iter().enumerate() {
                    validate_at(item_schema, item, &format!("{path}[{i}]"), errors);
                }
            }
        }
        Value::Object(map) => {
            if let Some(req) = obj.get("required").and_then(|v| v.as_array()) {
                for r in req.iter().filter_map(|v| v.as_str()) {
                    if !map.contains_key(r) {
                        errors.push(format!("{path}: missing required field `{r}`"));
                    }
                }
            }
            let props = obj.get("properties").and_then(|v| v.as_object());
            let disallow_extra = obj.get("additionalProperties") == Some(&Value::Bool(false));
            for (k, v) in map {
                if let Some(prop_schema) = props.and_then(|p| p.get(k)) {
                    validate_at(prop_schema, v, &format!("{path}.{k}"), errors);
                } else if disallow_extra {
                    errors.push(format!("{path}: unexpected additional property `{k}`"));
                }
            }
        }
        _ => {}
    }
}

fn matches_type(ty: &str, val: &Value) -> bool {
    match ty {
        "null" => val.is_null(),
        "boolean" => val.is_boolean(),
        "integer" => val.as_i64().is_some() || val.as_u64().is_some(),
        "number" => val.is_number(),
        "string" => val.is_string(),
        "array" => val.is_array(),
        "object" => val.is_object(),
        _ => true,
    }
}
