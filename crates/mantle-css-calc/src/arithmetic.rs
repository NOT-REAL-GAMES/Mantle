//! Parse a bounded CSS arithmetic expression and lower it to Rustscript. This
//! module checks dimensions; all execution remains in the existing VM.
use crate::{CalcError, CalcKind};
use cssparser::{BasicParseError, ParseError, ParseErrorKind, Parser, Token};

struct Expression {
    code: String,
    kind: CalcKind,
}
type Parsed = Result<Expression, ParseError<CalcError>>;

pub(super) fn lower(source: &str) -> Result<String, CalcError> {
    let mut parser = Parser::new(source);
    parser.set_nested_block_limit(32);
    let mut nodes = 0;
    let parsed = sum(&mut parser, 0, &mut nodes).and_then(|expression| {
        parser.expect_exhausted()?;
        Ok(expression.code)
    });
    parsed.map_err(|error| match error.kind {
        ParseErrorKind::Custom(error) => error,
        _ => CalcError::new("invalid CSS calc arithmetic"),
    })
}

fn sum(parser: &mut Parser<'_>, depth: usize, nodes: &mut usize) -> Parsed {
    let mut left = product(parser, depth, nodes)?;
    while let Ok(operator) = parser.try_parse(|parser| {
        if !matches!(parser.next_including_whitespace()?, Token::WhiteSpace(_)) {
            return Err(BasicParseError::unexpected_token());
        }
        let token = parser.next()?.clone();
        let operator = match token {
            Token::Delim(op @ ('+' | '-')) => op,
            _ => return Err(BasicParseError::unexpected_token()),
        };
        if !matches!(parser.next_including_whitespace()?, Token::WhiteSpace(_)) {
            return Err(BasicParseError::unexpected_token());
        }
        Ok(operator)
    }) {
        let right = product(parser, depth, nodes)?;
        if left.kind != right.kind {
            return Err(ParseError::custom(CalcError::new(
                "calc addition and subtraction require matching dimensions",
            )));
        }
        let code = match left.kind {
            CalcKind::Number => format!("({} {operator} {})", left.code, right.code),
            CalcKind::Length => format!(
                "css.{}({}, {})",
                if operator == '+' { "add" } else { "sub" },
                left.code,
                right.code
            ),
        };
        left = checked(parser, code, left.kind, nodes)?;
    }
    Ok(left)
}

fn product(parser: &mut Parser<'_>, depth: usize, nodes: &mut usize) -> Parsed {
    let mut left = atom(parser, depth, nodes)?;
    while let Ok(operator) = parser.try_parse(|parser| {
        let token = parser.next()?.clone();
        match token {
            Token::Delim(op @ ('*' | '/')) => Ok(op),
            _ => Err(BasicParseError::unexpected_token()),
        }
    }) {
        let right = atom(parser, depth, nodes)?;
        let (code, kind) = match (operator, left.kind, right.kind) {
            ('*', CalcKind::Number, CalcKind::Number) => (
                format!("({} * {})", left.code, right.code),
                CalcKind::Number,
            ),
            ('/', CalcKind::Number, CalcKind::Number) => (
                format!("css.divide({}, {})", left.code, right.code),
                CalcKind::Number,
            ),
            ('*', CalcKind::Length, CalcKind::Number) => (
                format!("css.scale({}, {})", left.code, right.code),
                CalcKind::Length,
            ),
            ('*', CalcKind::Number, CalcKind::Length) => (
                format!("css.scale({}, {})", right.code, left.code),
                CalcKind::Length,
            ),
            ('/', CalcKind::Length, CalcKind::Number) => (
                format!("css.div({}, {})", left.code, right.code),
                CalcKind::Length,
            ),
            _ => {
                return Err(ParseError::custom(CalcError::new(
                    "calc multiplication requires a scalar factor and division requires a scalar divisor",
                )));
            }
        };
        left = checked(parser, code, kind, nodes)?;
    }
    Ok(left)
}

fn atom(parser: &mut Parser<'_>, depth: usize, nodes: &mut usize) -> Parsed {
    if depth >= 32 {
        return Err(ParseError::custom(CalcError::new(
            "CSS calc nesting limit exceeded",
        )));
    }
    let token = parser.next()?.clone();
    match token {
        Token::Number { value, .. } if value.is_finite() => checked(
            parser,
            f64::from(value).to_string(),
            CalcKind::Number,
            nodes,
        ),
        Token::Percentage { unit_value, .. } if unit_value.is_finite() => checked(
            parser,
            format!("css.percent({})", f64::from(unit_value) * 100.0),
            CalcKind::Length,
            nodes,
        ),
        Token::Dimension { value, unit, .. } if value.is_finite() => {
            let unit = unit.to_ascii_lowercase();
            if ![
                "px", "em", "rem", "vw", "vh", "vmin", "vmax", "in", "cm", "mm", "q", "pt", "pc",
            ]
            .contains(&unit.as_str())
            {
                return Err(ParseError::custom(CalcError::new(format!(
                    "unsupported calc unit: {unit}"
                ))));
            }
            let helper = if unit == "in" { "inch" } else { unit.as_str() };
            checked(
                parser,
                format!("css.{helper}({})", f64::from(value)),
                CalcKind::Length,
                nodes,
            )
        }
        Token::ParenthesisBlock => parser.parse_nested_block(|nested| {
            let value = sum(nested, depth + 1, nodes)?;
            nested.expect_exhausted()?;
            Ok(value)
        }),
        Token::Function(name) if name.eq_ignore_ascii_case("calc") => {
            parser.parse_nested_block(|nested| {
                let value = sum(nested, depth + 1, nodes)?;
                nested.expect_exhausted()?;
                Ok(value)
            })
        }
        Token::Delim(op @ ('+' | '-')) => {
            let value = atom(parser, depth + 1, nodes)?;
            if op == '+' {
                return Ok(value);
            }
            let code = match value.kind {
                CalcKind::Number => format!("(-{})", value.code),
                CalcKind::Length => format!("css.scale({}, -1)", value.code),
            };
            checked(parser, code, value.kind, nodes)
        }
        _ => Err(BasicParseError::unexpected_token().into()),
    }
}

fn checked(_parser: &Parser<'_>, code: String, kind: CalcKind, nodes: &mut usize) -> Parsed {
    *nodes += 1;
    if *nodes > 2048 || code.len() > 64 * 1024 {
        return Err(ParseError::custom(CalcError::new(
            "CSS calc expression budget exceeded",
        )));
    }
    Ok(Expression { code, kind })
}
