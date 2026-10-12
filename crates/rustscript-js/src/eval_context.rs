//! Semantic-only enclosing context for direct eval. The authored Program is
//! parsed independently at its original offsets, then temporarily placed in a
//! fixed AST scaffold. No scaffold source or bytecode enters the guest program.
use super::{CompileLimits, JsEvalContext};
use oxc_allocator::{Allocator, Vec as ArenaVec, mantle_guard};
use oxc_ast::{AstKind, ast::*, builder::AstBuilder};
use oxc_ast_visit::Visit;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::{SourceType, Span};
use std::collections::BTreeSet;

pub(super) fn ordinary_error(program: &Program<'_>) -> Option<(Span, String)> {
    let semantic = SemanticBuilder::new_compiler().build(program);
    semantic.diagnostics.first().map(|error| {
        let span = error
            .labels
            .first()
            .map_or(Span::default(), |label| label.span());
        (span, error.message.chars().take(1024).collect())
    })
}

#[derive(Clone, Copy)]
enum ContextKind {
    Function,
    ObjectMethod,
    ClassMethod,
    Constructor,
    PrivateFunction,
    Initializer,
}
impl ContextKind {
    fn source(self) -> &'static str {
        match self {
            Self::Function => "(function() {});",
            Self::ObjectMethod => "({ method() {} });",
            Self::ClassMethod => "class Context { method() {} }",
            Self::Constructor => "class Context extends null { constructor() {} }",
            Self::PrivateFunction => "class Context { field = function() {}; }",
            Self::Initializer => "class Context { field = () => {}; }",
        }
    }
}

fn body_mut<'p, 'a>(program: &'p mut Program<'a>, kind: ContextKind) -> &'p mut FunctionBody<'a> {
    match kind {
        ContextKind::Function | ContextKind::ObjectMethod => {
            let Statement::ExpressionStatement(statement) = &mut program.body[0] else {
                unreachable!()
            };
            match statement.expression.get_inner_expression_mut() {
                Expression::FunctionExpression(function) => {
                    function.body.as_mut().expect("context function body")
                }
                Expression::ObjectExpression(object) => {
                    let ObjectPropertyKind::ObjectProperty(property) = &mut object.properties[0]
                    else {
                        unreachable!()
                    };
                    let Expression::FunctionExpression(function) = &mut property.value else {
                        unreachable!()
                    };
                    function.body.as_mut().expect("context method body")
                }
                _ => unreachable!(),
            }
        }
        _ => {
            let Statement::ClassDeclaration(class) = &mut program.body[0] else {
                unreachable!()
            };
            match &mut class.body.body[0] {
                ClassElement::MethodDefinition(method) => {
                    method.value.body.as_mut().expect("context method body")
                }
                ClassElement::PropertyDefinition(field) => {
                    match field.value.as_mut().expect("context initializer") {
                        Expression::FunctionExpression(function) => {
                            function.body.as_mut().expect("context function body")
                        }
                        Expression::ArrowFunctionExpression(arrow) => {
                            let ArrowFunctionBody::FunctionBody(body) = &mut arrow.body else {
                                unreachable!()
                            };
                            body
                        }
                        _ => unreachable!(),
                    }
                }
                _ => unreachable!(),
            }
        }
    }
}

pub(super) fn check<'a>(
    program: &mut Program<'a>,
    context: &JsEvalContext,
    allocator: &'a Allocator,
    limits: CompileLimits,
    ast_nodes: &mut usize,
) -> Option<(Span, String)> {
    // CommonJS parser context admits new.target, but also permits return. Eval
    // remains a Script grammar goal: return may occur only in authored nested
    // functions, never in the eval's statement list or its nested blocks.
    struct Returns {
        functions: usize,
        invalid: Option<Span>,
    }
    impl<'a> Visit<'a> for Returns {
        fn enter_node(&mut self, kind: AstKind<'a>) {
            match kind {
                AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) => self.functions += 1,
                AstKind::ReturnStatement(statement)
                    if self.functions == 0 && self.invalid.is_none() =>
                {
                    self.invalid = Some(statement.span)
                }
                _ => {}
            }
        }
        fn leave_node(&mut self, kind: AstKind<'a>) {
            if matches!(
                kind,
                AstKind::Function(_) | AstKind::ArrowFunctionExpression(_)
            ) {
                self.functions -= 1;
            }
        }
    }
    let mut returns = Returns {
        functions: 0,
        invalid: None,
    };
    returns.visit_program(program);
    if let Some(span) = returns.invalid {
        return Some((span, "return is not permitted in eval code".into()));
    }

    let kind = if context.in_class_initializer {
        ContextKind::Initializer
    } else if context.allow_super_call {
        ContextKind::Constructor
    } else if context.allow_super_property {
        if context.private_names.is_empty() && !context.strict {
            ContextKind::ObjectMethod
        } else {
            ContextKind::ClassMethod
        }
    } else if !context.private_names.is_empty() {
        ContextKind::PrivateFunction
    } else if context.allow_new_target {
        ContextKind::Function
    } else {
        return ordinary_error(program);
    };
    // This additional fixed parse uses the same active parser/arena quota as the
    // authored source. Private declarations are AST nodes, not interpolated text.
    let mut scaffold = Parser::new(allocator, kind.source(), SourceType::script()).parse();
    assert!(
        !scaffold.fatal_error && scaffold.diagnostics.is_empty(),
        "fixed eval context grammar"
    );
    if !context.private_names.is_empty() {
        let builder = AstBuilder::new(allocator);
        let Statement::ClassDeclaration(class) = &mut scaffold.program.body[0] else {
            unreachable!()
        };
        let names: BTreeSet<_> = context.private_names.iter().map(String::as_str).collect();
        for name in names {
            let name = allocator.alloc_str(name);
            class.body.body.push(ClassElement::new_property_definition(
                Span::default(),
                PropertyDefinitionType::PropertyDefinition,
                ArenaVec::new_in(&allocator),
                PropertyKey::new_private_identifier(Span::default(), name, &builder),
                None,
                None,
                false,
                false,
                false,
                false,
                false,
                false,
                false,
                None,
                &builder,
            ));
        }
    }
    struct Count(usize);
    impl<'a> Visit<'a> for Count {
        fn enter_node(&mut self, _: AstKind<'a>) {
            self.0 += 1;
        }
    }
    let mut count = Count(0);
    count.visit_program(&scaffold.program);
    *ast_nodes = ast_nodes
        .checked_add(count.0)
        .filter(|count| *count <= limits.ast_nodes)
        .unwrap_or_else(|| mantle_guard::fail("JavaScript AST node limit exceeded"));
    // Semantic source checks (e.g. legacy octal spelling) must inspect the actual
    // authored bytes. Synthetic nodes contain no source-sensitive literals.
    scaffold.program.source_text = program.source_text;
    let body = body_mut(&mut scaffold.program, kind);
    std::mem::swap(&mut body.directives, &mut program.directives);
    std::mem::swap(&mut body.statements, &mut program.body);
    let result = ordinary_error(&scaffold.program);
    let body = body_mut(&mut scaffold.program, kind);
    std::mem::swap(&mut body.directives, &mut program.directives);
    std::mem::swap(&mut body.statements, &mut program.body);
    result
}
