//! Port of `wp-includes/pomo/plural-forms.php` (`Plural_Forms`).

use std::collections::HashMap;

const OP_CHARS: &str = "|&><!=%?:";

fn op_precedence(op: &str) -> Option<u8> {
    match op {
        "%" => Some(6),
        "<" | "<=" | ">" | ">=" => Some(5),
        "==" | "!=" => Some(4),
        "&&" => Some(3),
        "||" => Some(2),
        "?:" | "?" => Some(1),
        "(" | ")" => Some(0),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Var,
    Value(i64),
    Op(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StackVal {
    Int(i64),
    Bool(bool),
}

impl StackVal {
    fn as_int(self) -> i64 {
        match self {
            Self::Int(n) => n,
            Self::Bool(b) => i64::from(b),
        }
    }

    fn as_bool(self) -> bool {
        match self {
            Self::Int(n) => n != 0,
            Self::Bool(b) => b,
        }
    }
}

/// Gettext `Plural-Forms` parser and evaluator (`Plural_Forms`).
#[derive(Debug, Clone)]
pub struct PluralForms {
    tokens: Vec<Token>,
    cache: HashMap<i64, i64>,
}

impl PluralForms {
    /// `Plural_Forms::__construct( $str )`.
    pub fn new(expr: &str) -> Result<Self, String> {
        let mut pf = Self {
            tokens: Vec::new(),
            cache: HashMap::new(),
        };
        pf.parse(expr)?;
        Ok(pf)
    }

    /// `Plural_Forms::parse( $str )`.
    pub fn parse(&mut self, expr: &str) -> Result<(), String> {
        let bytes = expr.as_bytes();
        let len = bytes.len();
        let mut pos = 0usize;
        let mut output: Vec<Token> = Vec::new();
        let mut stack: Vec<String> = Vec::new();

        while pos < len {
            let next = bytes[pos];
            match next {
                b' ' | b'\t' => {
                    pos += 1;
                }
                b'n' => {
                    output.push(Token::Var);
                    pos += 1;
                }
                b'(' => {
                    stack.push("(".to_string());
                    pos += 1;
                }
                b')' => {
                    let mut found = false;
                    while let Some(o2) = stack.last() {
                        if o2 != "(" {
                            let op = stack.pop().unwrap();
                            output.push(Token::Op(op));
                            continue;
                        }
                        stack.pop();
                        found = true;
                        break;
                    }
                    if !found {
                        return Err("Mismatched parentheses".to_string());
                    }
                    pos += 1;
                }
                b'|' | b'&' | b'>' | b'<' | b'!' | b'=' | b'%' | b'?' => {
                    let mut end = pos;
                    while end < len && OP_CHARS.as_bytes().contains(&bytes[end]) {
                        end += 1;
                    }
                    let operator = &expr[pos..end];
                    let Some(op_prec) = op_precedence(operator) else {
                        return Err(format!("Unknown operator \"{operator}\""));
                    };
                    while let Some(o2) = stack.last() {
                        let o2_prec = op_precedence(o2).unwrap_or(0);
                        if operator == "?:" || operator == "?" {
                            if op_prec >= o2_prec {
                                break;
                            }
                        } else if op_prec > o2_prec {
                            break;
                        }
                        let popped = stack.pop().unwrap();
                        output.push(Token::Op(popped));
                    }
                    stack.push(operator.to_string());
                    pos = end;
                }
                b':' => {
                    let mut found = false;
                    while let Some(o2) = stack.last() {
                        if o2 != "?" {
                            let popped = stack.pop().unwrap();
                            output.push(Token::Op(popped));
                            continue;
                        }
                        let last = stack.last_mut().unwrap();
                        *last = "?:".to_string();
                        found = true;
                        break;
                    }
                    if !found {
                        return Err("Missing starting \"?\" ternary operator".to_string());
                    }
                    pos += 1;
                }
                b'0'..=b'9' => {
                    let mut end = pos;
                    while end < len && bytes[end].is_ascii_digit() {
                        end += 1;
                    }
                    let val: i64 = expr[pos..end].parse().unwrap_or(i64::MAX);
                    output.push(Token::Value(val));
                    pos = end;
                }
                _ => {
                    let sym = expr[pos..]
                        .chars()
                        .next()
                        .map(|c| c.to_string())
                        .unwrap_or_default();
                    return Err(format!("Unknown symbol \"{sym}\""));
                }
            }
        }

        while let Some(o2) = stack.pop() {
            if o2 == "(" || o2 == ")" {
                return Err("Mismatched parentheses".to_string());
            }
            output.push(Token::Op(o2));
        }

        self.tokens = output;
        Ok(())
    }

    /// `Plural_Forms::get( $num )`.
    pub fn get(&mut self, num: i64) -> Result<i64, String> {
        if let Some(&cached) = self.cache.get(&num) {
            return Ok(cached);
        }
        let val = self.execute(num)?;
        self.cache.insert(num, val);
        Ok(val)
    }

    /// `Plural_Forms::execute( $n )`.
    pub fn execute(&self, n: i64) -> Result<i64, String> {
        let mut stack: Vec<StackVal> = Vec::new();
        for tok in &self.tokens {
            match tok {
                Token::Var => stack.push(StackVal::Int(n)),
                Token::Value(v) => stack.push(StackVal::Int(*v)),
                Token::Op(op) => match op.as_str() {
                    "%" => {
                        let v2 = stack.pop().unwrap_or(StackVal::Int(0)).as_int();
                        let v1 = stack.pop().unwrap_or(StackVal::Int(0)).as_int();
                        if v2 == 0 {
                            return Err("Modulo by zero".to_string());
                        }
                        stack.push(StackVal::Int(v1 % v2));
                    }
                    "||" => {
                        let v2 = stack.pop().unwrap_or(StackVal::Int(0)).as_bool();
                        let v1 = stack.pop().unwrap_or(StackVal::Int(0)).as_bool();
                        stack.push(StackVal::Bool(v1 || v2));
                    }
                    "&&" => {
                        let v2 = stack.pop().unwrap_or(StackVal::Int(0)).as_bool();
                        let v1 = stack.pop().unwrap_or(StackVal::Int(0)).as_bool();
                        stack.push(StackVal::Bool(v1 && v2));
                    }
                    "<" => {
                        let v2 = stack.pop().unwrap_or(StackVal::Int(0)).as_int();
                        let v1 = stack.pop().unwrap_or(StackVal::Int(0)).as_int();
                        stack.push(StackVal::Bool(v1 < v2));
                    }
                    "<=" => {
                        let v2 = stack.pop().unwrap_or(StackVal::Int(0)).as_int();
                        let v1 = stack.pop().unwrap_or(StackVal::Int(0)).as_int();
                        stack.push(StackVal::Bool(v1 <= v2));
                    }
                    ">" => {
                        let v2 = stack.pop().unwrap_or(StackVal::Int(0)).as_int();
                        let v1 = stack.pop().unwrap_or(StackVal::Int(0)).as_int();
                        stack.push(StackVal::Bool(v1 > v2));
                    }
                    ">=" => {
                        let v2 = stack.pop().unwrap_or(StackVal::Int(0)).as_int();
                        let v1 = stack.pop().unwrap_or(StackVal::Int(0)).as_int();
                        stack.push(StackVal::Bool(v1 >= v2));
                    }
                    "!=" => {
                        let v2 = stack.pop().unwrap_or(StackVal::Int(0));
                        let v1 = stack.pop().unwrap_or(StackVal::Int(0));
                        stack.push(StackVal::Bool(v1 != v2));
                    }
                    "==" => {
                        let v2 = stack.pop().unwrap_or(StackVal::Int(0));
                        let v1 = stack.pop().unwrap_or(StackVal::Int(0));
                        stack.push(StackVal::Bool(v1 == v2));
                    }
                    "?:" => {
                        let v3 = stack.pop().unwrap_or(StackVal::Int(0));
                        let v2 = stack.pop().unwrap_or(StackVal::Int(0));
                        let v1 = stack.pop().unwrap_or(StackVal::Int(0));
                        stack.push(if v1.as_bool() { v2 } else { v3 });
                    }
                    other => {
                        return Err(format!("Unknown operator \"{other}\""));
                    }
                },
            }
        }
        if stack.len() != 1 {
            return Err("Too many values remaining on the stack".to_string());
        }
        Ok(stack[0].as_int())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plural_forms_handles_deep_nesting_and_multibyte_without_panic() {
        let deep = format!("{}n{}", "(".repeat(200), ")".repeat(200));
        let _ = PluralForms::new(&deep);
        let err = PluralForms::new("é").unwrap_err();
        assert!(err.contains("Unknown symbol"));
    }
}
