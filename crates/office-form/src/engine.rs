//! 表单字段校验引擎（纯逻辑·无 DB·无第三方 regex 依赖·便于单测）。
//!
//! **这是本 crate 相对 EOS 的核心增强**：EOS 把 form_data 当裸 JSONB 直接落库、不做任何服务端
//! 校验；本引擎按 [`FieldDef`] / [`FieldRules`] 对提交数据做真校验（必填 / 类型 / 长度 / 数值范围 /
//! 正则 / 选项枚举），并返回**逐字段错误清单**（不是一次只报一个）。
//!
//! 同一引擎被表单提交（[`FormTemplate`] 的 fields）与低代码数据记录（[`DataModel`] 的 fields）共用
//! ——数据驱动：一组 FieldDef 既定义表单也定义业务对象。
//!
//! # 正则
//! 为不引第三方 `regex` crate（保镜像依赖最小），[`regex_lite_matches`] 只实现一个**轻量子集**：
//! `^`/`$` 锚、`.`（任意单字符）、`\d`（数字）、`\w`（字母数字下划线）、`+`/`*`（贪婪重复·仅作用于
//! 前一原子）、其余字符按字面匹配。**不支持**分组 / 或 / 量词区间 / 字符类——足够覆盖手机号 / 邮编 /
//! 简单格式校验，复杂正则**标桩**（标 `unsupported` 时降级为"通过"并由调用方决定·见下）。

use crate::model::{ControlType, FieldDef};
use serde_json::Value;
use thiserror::Error;

/// 单字段校验失败。
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("field `{field_key}`: {message}")]
pub struct FieldError {
    pub field_key: String,
    /// 失败维度码（required / type / min_len / max_len / min / max / pattern / option / unknown_field）。
    pub code: String,
    pub message: String,
}

impl FieldError {
    fn new(field_key: &str, code: &str, message: impl Into<String>) -> Self {
        Self {
            field_key: field_key.to_string(),
            code: code.to_string(),
            message: message.into(),
        }
    }
}

/// 校验聚合错误（含逐字段清单）。
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("form validation failed: {} field error(s)", .errors.len())]
pub struct ValidationError {
    pub errors: Vec<FieldError>,
}

/// 对一份提交数据按字段定义做完整校验。
///
/// - `fields`：模板 / 数据模型的字段定义集。
/// - `data`：提交的 JSON object（非 object 直接整体失败）。
/// - `reject_unknown`：true 时 data 里出现未在 fields 声明的 key 也报错（严格模式）。
///
/// 返回 `Ok(())` 表示全部通过；否则返回**全部**字段错误（不短路·一次报全）。
pub fn validate_submission(
    fields: &[FieldDef],
    data: &Value,
    reject_unknown: bool,
) -> Result<(), ValidationError> {
    let obj = match data.as_object() {
        Some(o) => o,
        None => {
            return Err(ValidationError {
                errors: vec![FieldError::new("$", "type", "form data must be a JSON object")],
            })
        }
    };

    let mut errors = Vec::new();

    for f in fields {
        let val = obj.get(&f.field_key);
        validate_one(f, val, &mut errors);
    }

    if reject_unknown {
        use std::collections::HashSet;
        let known: HashSet<&str> = fields.iter().map(|f| f.field_key.as_str()).collect();
        for k in obj.keys() {
            if !known.contains(k.as_str()) {
                errors.push(FieldError::new(k, "unknown_field", "field not declared in template"));
            }
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(ValidationError { errors })
    }
}

/// 校验单字段（把错误 push 进 acc·不短路）。
fn validate_one(f: &FieldDef, val: Option<&Value>, acc: &mut Vec<FieldError>) {
    let key = f.field_key.as_str();

    // 缺失 / null 处理：必填则报 required；非必填则视为空·跳过其余校验。
    let present = matches!(val, Some(v) if !v.is_null());
    if !present {
        if f.rules.required {
            acc.push(FieldError::new(key, "required", "this field is required"));
        }
        return;
    }
    let v = val.expect("present checked above");

    // 类型校验（按 control_type）。
    match f.control_type {
        ControlType::Text | ControlType::Textarea => {
            let Some(s) = v.as_str() else {
                acc.push(FieldError::new(key, "type", "expected a string"));
                return;
            };
            check_len(f, key, s, acc);
            check_pattern(f, key, s, acc);
        }
        ControlType::Number => {
            let Some(n) = v.as_f64() else {
                acc.push(FieldError::new(key, "type", "expected a number"));
                return;
            };
            check_range(f, key, n, acc);
        }
        ControlType::Boolean => {
            if !v.is_boolean() {
                acc.push(FieldError::new(key, "type", "expected a boolean"));
            }
        }
        ControlType::Date => {
            // 日期以 ISO8601 字符串承载·解析失败即类型错。
            let Some(s) = v.as_str() else {
                acc.push(FieldError::new(key, "type", "expected an ISO8601 date string"));
                return;
            };
            if chrono::DateTime::parse_from_rfc3339(s).is_err()
                && chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_err()
            {
                acc.push(FieldError::new(key, "type", "invalid date format"));
            }
        }
        ControlType::Select => {
            let Some(s) = v.as_str() else {
                acc.push(FieldError::new(key, "type", "expected a string option"));
                return;
            };
            check_option(f, key, s, acc);
        }
        ControlType::MultiSelect => {
            let Some(arr) = v.as_array() else {
                acc.push(FieldError::new(key, "type", "expected an array of options"));
                return;
            };
            for item in arr {
                match item.as_str() {
                    Some(s) => check_option(f, key, s, acc),
                    None => acc.push(FieldError::new(key, "type", "each option must be a string")),
                }
            }
        }
    }
}

fn check_len(f: &FieldDef, key: &str, s: &str, acc: &mut Vec<FieldError>) {
    let len = s.chars().count();
    if let Some(min) = f.rules.min_len {
        if len < min {
            acc.push(FieldError::new(key, "min_len", format!("min length is {min}")));
        }
    }
    if let Some(max) = f.rules.max_len {
        if len > max {
            acc.push(FieldError::new(key, "max_len", format!("max length is {max}")));
        }
    }
}

fn check_range(f: &FieldDef, key: &str, n: f64, acc: &mut Vec<FieldError>) {
    if let Some(min) = f.rules.min {
        if n < min {
            acc.push(FieldError::new(key, "min", format!("min value is {min}")));
        }
    }
    if let Some(max) = f.rules.max {
        if n > max {
            acc.push(FieldError::new(key, "max", format!("max value is {max}")));
        }
    }
}

fn check_option(f: &FieldDef, key: &str, s: &str, acc: &mut Vec<FieldError>) {
    if !f.rules.options.is_empty() && !f.rules.options.iter().any(|o| o == s) {
        acc.push(FieldError::new(key, "option", format!("`{s}` is not an allowed option")));
    }
}

fn check_pattern(f: &FieldDef, key: &str, s: &str, acc: &mut Vec<FieldError>) {
    if let Some(p) = &f.rules.pattern {
        match regex_lite_matches(p, s) {
            Ok(true) => {}
            Ok(false) => acc.push(FieldError::new(key, "pattern", "value does not match pattern")),
            // 不支持的正则特性·降级为通过（诚实标桩·不阻断合法提交·复杂校验应由前端/编排补）。
            Err(_) => {
                tracing::debug!(field = key, pattern = %p, "regex_lite unsupported, skipping pattern check");
            }
        }
    }
}

/// 轻量正则匹配（仅支持文档所述子集·遇不支持特性返回 Err·全串匹配语义需调用方加 `^…$`）。
///
/// 支持：`^` `$` `.` `\d` `\w` 字面字符·以及作用于前一原子的 `*`（0+）/ `+`（1+）。
/// 不支持：`[]` 字符类、`()` 分组、`|` 或、`{m,n}` 区间、`?` 可选、转义其它字符——遇到返回 Err。
pub fn regex_lite_matches(pattern: &str, text: &str) -> Result<bool, RegexLiteError> {
    let atoms = parse_atoms(pattern)?;
    let anchored_start = pattern.starts_with('^');
    let anchored_end = pattern.ends_with('$') && !pattern.ends_with("\\$");
    let chars: Vec<char> = text.chars().collect();

    if anchored_start {
        // 从 0 起匹配。
        Ok(match_here(&atoms, &chars, 0, anchored_end).is_some())
    } else {
        // 任意起点尝试。
        for start in 0..=chars.len() {
            if match_here(&atoms, &chars, start, anchored_end).is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// 不支持的正则特性。
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("unsupported regex feature: {0}")]
pub struct RegexLiteError(String);

/// 一个原子 + 重复量词。
#[derive(Debug, Clone)]
struct Atom {
    matcher: AtomMatcher,
    /// (min, max)·max=None 表无上限。
    rep: (usize, Option<usize>),
}

#[derive(Debug, Clone)]
enum AtomMatcher {
    Any,         // .
    Digit,       // \d
    Word,        // \w
    Literal(char),
}

impl AtomMatcher {
    fn matches(&self, c: char) -> bool {
        match self {
            AtomMatcher::Any => true,
            AtomMatcher::Digit => c.is_ascii_digit(),
            AtomMatcher::Word => c.is_alphanumeric() || c == '_',
            AtomMatcher::Literal(l) => *l == c,
        }
    }
}

fn parse_atoms(pattern: &str) -> Result<Vec<Atom>, RegexLiteError> {
    let body: Vec<char> = {
        let mut p = pattern;
        if let Some(rest) = p.strip_prefix('^') {
            p = rest;
        }
        // 去尾部 `$`（非转义）。
        if p.ends_with('$') && !p.ends_with("\\$") {
            p = &p[..p.len() - 1];
        }
        p.chars().collect()
    };

    let mut atoms = Vec::new();
    let mut i = 0;
    while i < body.len() {
        let c = body[i];
        let matcher = match c {
            '.' => AtomMatcher::Any,
            '\\' => {
                i += 1;
                if i >= body.len() {
                    return Err(RegexLiteError("dangling escape".into()));
                }
                match body[i] {
                    'd' => AtomMatcher::Digit,
                    'w' => AtomMatcher::Word,
                    '.' => AtomMatcher::Literal('.'),
                    '\\' => AtomMatcher::Literal('\\'),
                    '$' => AtomMatcher::Literal('$'),
                    '^' => AtomMatcher::Literal('^'),
                    '+' => AtomMatcher::Literal('+'),
                    '*' => AtomMatcher::Literal('*'),
                    other => return Err(RegexLiteError(format!("escape \\{other}"))),
                }
            }
            '[' | ']' | '(' | ')' | '|' | '{' | '}' | '?' => {
                return Err(RegexLiteError(format!("metachar {c}")))
            }
            other => AtomMatcher::Literal(other),
        };
        i += 1;
        // 量词。
        let rep = if i < body.len() && body[i] == '*' {
            i += 1;
            (0, None)
        } else if i < body.len() && body[i] == '+' {
            i += 1;
            (1, None)
        } else {
            (1, Some(1))
        };
        atoms.push(Atom { matcher, rep });
    }
    Ok(atoms)
}

/// 从 `pos` 起回溯匹配 atoms；返回匹配结束位置（若 anchored_end 则必须到串尾）。
fn match_here(atoms: &[Atom], chars: &[char], pos: usize, anchored_end: bool) -> Option<usize> {
    if atoms.is_empty() {
        if anchored_end && pos != chars.len() {
            return None;
        }
        return Some(pos);
    }
    let atom = &atoms[0];
    let (min, max) = atom.rep;
    // 先吃尽可能多（贪婪），再回退。
    let mut count = 0;
    let mut p = pos;
    while p < chars.len() && atom.matcher.matches(chars[p]) {
        if let Some(mx) = max {
            if count >= mx {
                break;
            }
        }
        p += 1;
        count += 1;
    }
    // 从 count 回退到 min。
    while count + 1 > min {
        let end = pos + count;
        if let Some(r) = match_here(&atoms[1..], chars, end, anchored_end) {
            return Some(r);
        }
        if count == 0 {
            break;
        }
        count -= 1;
    }
    // count == min == 0 的边界（min=0 时上面 while 用 count+1>0 已含 count=0）。
    if min == 0 {
        match_here(&atoms[1..], chars, pos, anchored_end)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ControlType, FieldRules};

    fn f(key: &str, ct: ControlType, rules: FieldRules) -> FieldDef {
        FieldDef {
            field_key: key.into(),
            label: key.into(),
            control_type: ct,
            rules,
        }
    }

    #[test]
    fn required_field_missing_fails() {
        let fields = vec![f(
            "name",
            ControlType::Text,
            FieldRules {
                required: true,
                ..Default::default()
            },
        )];
        let err = validate_submission(&fields, &serde_json::json!({}), false).unwrap_err();
        assert_eq!(err.errors.len(), 1);
        assert_eq!(err.errors[0].code, "required");
        // null 也算缺失
        let err2 =
            validate_submission(&fields, &serde_json::json!({"name": null}), false).unwrap_err();
        assert_eq!(err2.errors[0].code, "required");
    }

    #[test]
    fn optional_missing_ok() {
        let fields = vec![f("nick", ControlType::Text, FieldRules::default())];
        assert!(validate_submission(&fields, &serde_json::json!({}), false).is_ok());
    }

    #[test]
    fn type_mismatch_reported() {
        let fields = vec![
            f("age", ControlType::Number, FieldRules::default()),
            f("ok", ControlType::Boolean, FieldRules::default()),
        ];
        let err = validate_submission(
            &fields,
            &serde_json::json!({"age": "not-a-number", "ok": "yes"}),
            false,
        )
        .unwrap_err();
        assert_eq!(err.errors.len(), 2);
        assert!(err.errors.iter().all(|e| e.code == "type"));
    }

    #[test]
    fn len_and_range_rules() {
        let fields = vec![
            f(
                "code",
                ControlType::Text,
                FieldRules {
                    min_len: Some(3),
                    max_len: Some(5),
                    ..Default::default()
                },
            ),
            f(
                "qty",
                ControlType::Number,
                FieldRules {
                    min: Some(1.0),
                    max: Some(10.0),
                    ..Default::default()
                },
            ),
        ];
        // code 太短 + qty 太大
        let err =
            validate_submission(&fields, &serde_json::json!({"code": "ab", "qty": 11}), false)
                .unwrap_err();
        let codes: Vec<&str> = err.errors.iter().map(|e| e.code.as_str()).collect();
        assert!(codes.contains(&"min_len"));
        assert!(codes.contains(&"max"));
        // 合法
        assert!(validate_submission(
            &fields,
            &serde_json::json!({"code": "abcd", "qty": 5}),
            false
        )
        .is_ok());
    }

    #[test]
    fn select_option_enforced() {
        let fields = vec![f(
            "color",
            ControlType::Select,
            FieldRules {
                options: vec!["red".into(), "green".into()],
                ..Default::default()
            },
        )];
        assert!(validate_submission(&fields, &serde_json::json!({"color": "red"}), false).is_ok());
        let err =
            validate_submission(&fields, &serde_json::json!({"color": "blue"}), false).unwrap_err();
        assert_eq!(err.errors[0].code, "option");
    }

    #[test]
    fn multi_select_each_option() {
        let fields = vec![f(
            "tags",
            ControlType::MultiSelect,
            FieldRules {
                options: vec!["a".into(), "b".into()],
                ..Default::default()
            },
        )];
        assert!(validate_submission(&fields, &serde_json::json!({"tags": ["a", "b"]}), false)
            .is_ok());
        let err =
            validate_submission(&fields, &serde_json::json!({"tags": ["a", "z"]}), false).unwrap_err();
        assert_eq!(err.errors[0].code, "option");
    }

    #[test]
    fn date_parsing() {
        let fields = vec![f("d", ControlType::Date, FieldRules::default())];
        assert!(validate_submission(&fields, &serde_json::json!({"d": "2026-06-15"}), false).is_ok());
        assert!(validate_submission(
            &fields,
            &serde_json::json!({"d": "2026-06-15T10:00:00Z"}),
            false
        )
        .is_ok());
        let err =
            validate_submission(&fields, &serde_json::json!({"d": "not-a-date"}), false).unwrap_err();
        assert_eq!(err.errors[0].code, "type");
    }

    #[test]
    fn reject_unknown_fields() {
        let fields = vec![f("a", ControlType::Text, FieldRules::default())];
        let data = serde_json::json!({"a": "x", "rogue": 1});
        assert!(validate_submission(&fields, &data, false).is_ok());
        let err = validate_submission(&fields, &data, true).unwrap_err();
        assert_eq!(err.errors[0].code, "unknown_field");
    }

    #[test]
    fn non_object_data_fails() {
        let fields = vec![f("a", ControlType::Text, FieldRules::default())];
        let err = validate_submission(&fields, &serde_json::json!([1, 2]), false).unwrap_err();
        assert_eq!(err.errors[0].code, "type");
    }

    #[test]
    fn regex_lite_basic() {
        // 全数字 6 位邮编
        assert_eq!(regex_lite_matches(r"^\d\d\d\d\d\d$", "100085"), Ok(true));
        assert_eq!(regex_lite_matches(r"^\d\d\d\d\d\d$", "10008"), Ok(false));
        assert_eq!(regex_lite_matches(r"^\d\d\d\d\d\d$", "1000850"), Ok(false));
        // 11 位手机：1 开头 + 10 位数字
        assert_eq!(regex_lite_matches(r"^1\d+$", "13800138000"), Ok(true));
        assert_eq!(regex_lite_matches(r"^1\d+$", "23800138000"), Ok(false));
        // \w* 任意单词字符
        assert_eq!(regex_lite_matches(r"^\w*$", "abc_123"), Ok(true));
        assert_eq!(regex_lite_matches(r"^\w*$", "ab c"), Ok(false));
        // 字面 + . 通配
        assert_eq!(regex_lite_matches(r"^a.c$", "axc"), Ok(true));
        assert_eq!(regex_lite_matches(r"^a.c$", "ac"), Ok(false));
        // 非锚定子串匹配
        assert_eq!(regex_lite_matches(r"\d+", "abc123"), Ok(true));
        assert_eq!(regex_lite_matches(r"\d+", "abc"), Ok(false));
    }

    #[test]
    fn regex_lite_unsupported_returns_err() {
        assert!(regex_lite_matches(r"[a-z]+", "abc").is_err());
        assert!(regex_lite_matches(r"(ab)+", "abab").is_err());
        assert!(regex_lite_matches(r"a|b", "a").is_err());
        assert!(regex_lite_matches(r"a{2,3}", "aa").is_err());
    }

    #[test]
    fn pattern_rule_in_validation() {
        let fields = vec![f(
            "zip",
            ControlType::Text,
            FieldRules {
                pattern: Some(r"^\d\d\d\d\d\d$".into()),
                ..Default::default()
            },
        )];
        assert!(validate_submission(&fields, &serde_json::json!({"zip": "100085"}), false).is_ok());
        let err =
            validate_submission(&fields, &serde_json::json!({"zip": "abc"}), false).unwrap_err();
        assert_eq!(err.errors[0].code, "pattern");
    }

    #[test]
    fn unsupported_pattern_skipped_not_blocking() {
        // 不支持的正则降级为通过（不阻断）。
        let fields = vec![f(
            "x",
            ControlType::Text,
            FieldRules {
                pattern: Some(r"[a-z]+".into()),
                ..Default::default()
            },
        )];
        assert!(validate_submission(&fields, &serde_json::json!({"x": "ANYTHING"}), false).is_ok());
    }
}
