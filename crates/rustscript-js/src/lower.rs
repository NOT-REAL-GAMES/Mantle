use crate::{CompileLimits, Diagnostic, diagnostic, string_units};
use oxc_ast::ast::*;
use oxc_span::{GetSpan, Span};
use rustscript_vm::js::{
    JsBinaryOp as B, JsClassMethodKind, JsConstant as C, JsFunction, JsInstruction as I,
    JsLexicalBinding, JsLocation, JsModule, JsModuleExport, JsModuleImport, JsModuleRequest,
    JsParameterPlan, JsProgram, JsProgramSource, JsUnaryOp as U,
};

#[path = "bindings.rs"]
mod bindings;
#[path = "class_elements.rs"]
mod class_elements;
#[path = "declarations.rs"]
mod declarations;
#[path = "module_records.rs"]
mod module_records;
#[path = "with_scope.rs"]
mod with_scope;
use std::collections::{BTreeMap, BTreeSet};

type R<T> = Result<T, Diagnostic>;
struct Control {
    labels: Vec<String>,
    is_loop: bool,
    unlabeled_break: bool,
    breaks: Vec<usize>,
    continues: Vec<usize>,
    break_scopes: usize,
    break_handlers: usize,
    continue_scopes: usize,
    continue_handlers: usize,
}
struct FunctionBuilder {
    function: JsFunction,
    // Transparent computed-class-name helpers inherit this lexical permission
    // without becoming async functions or creating a second Promise.
    await_allowed: bool,
    controls: Vec<Control>,
    scopes: usize,
    handlers: usize,
    completion: Option<u16>,
    annex_blocked: BTreeMap<String, usize>,
    annex_names: BTreeMap<String, u16>,
    annex_declarations: BTreeMap<u32, u16>,
    /// Short-circuit jumps of the optional chains being lowered, innermost last.
    chain_exits: Vec<Vec<usize>>,
    /// Temporaries shared by every `with` reference lowered in this function.
    with_scratch: Option<with_scope::WithScratch>,
    /// Code that runs as part of a module body, where `await` is top-level.
    module_top: bool,
}
struct Compiler<'s> {
    url: &'s str,
    source: &'s str,
    limits: CompileLimits,
    functions: Vec<JsFunction>,
    count: usize,
    template_sites: u32,
    depth: usize,
    lines: Vec<usize>,
    utf16_corrections: Vec<(usize, usize)>,
    script_completion: C,
    /// Enclosing `with` statements, counted through nested functions. Direct
    /// eval code starts at one when its caller is inside a `with` statement.
    with_depth: usize,
    /// Source range per function, indexed like `functions`; internal helper
    /// functions have none.
    spans: Vec<Option<(u32, u32)>>,
    /// Replaces the next function's own span: a method reports its whole
    /// definition and a class constructor reports the class.
    source_override: Option<Span>,
    /// Import and export tables when compiling with the module goal.
    module: Option<JsModule>,
    top_level_await: bool,
}
enum Arguments {
    Fixed(Vec<u16>),
    Dynamic(u16),
}
#[derive(Clone)]
enum Place {
    Name(String),
    /// An identifier resolved inside a `with` statement: `base` holds the
    /// accepted binding object, or undefined for an ordinary name.
    With {
        base: u16,
        key: u16,
        name: String,
    },
    Private {
        object: u16,
        name: String,
    },
    Property {
        object: u16,
        key: u16,
        prepared: bool,
    },
    Super {
        base: u16,
        receiver: u16,
        key: u16,
        prepared: bool,
    },
}

pub(crate) fn compile(
    url: &str,
    source: &str,
    ast: &Program<'_>,
    limits: CompileLimits,
    inherited_strict: bool,
    in_with: bool,
) -> R<JsProgram> {
    let mut lines = vec![0];
    let mut utf16_corrections = vec![(0, 0)];
    let mut correction = 0;
    let mut previous_cr = false;
    for (i, ch) in source.char_indices() {
        if ch == '\n' && previous_cr {
            *lines.last_mut().expect("initial source line") = i + 1;
        } else if matches!(ch, '\r' | '\n' | '\u{2028}' | '\u{2029}') {
            lines.push(i + ch.len_utf8());
        }
        previous_cr = ch == '\r';
        let extra = ch.len_utf8() - ch.len_utf16();
        if extra != 0 {
            correction += extra;
            utf16_corrections.push((i + ch.len_utf8(), correction));
        }
    }
    let mut c = Compiler {
        url,
        source,
        limits,
        functions: vec![],
        count: 0,
        template_sites: 0,
        depth: 0,
        lines,
        utf16_corrections,
        script_completion: ast.directives.last().map_or(C::Undefined, |directive| {
            C::String(
                string_units(
                    directive.expression.value.as_str(),
                    directive.expression.lone_surrogates,
                )
                .into(),
            )
        }),
        with_depth: usize::from(in_with),
        spans: vec![],
        source_override: None,
        module: None,
        top_level_await: false,
    };
    let strict = inherited_strict
        || ast.source_type.is_module()
        || ast
            .directives
            .iter()
            .any(|d| d.directive.as_str() == "use strict");
    let name = if ast.source_type.is_module() {
        c.module = Some(c.module_tables(&ast.body)?);
        module_records::ENTRY
    } else {
        "<script>"
    };
    let entry = c.body(name.into(), vec![], &ast.body, strict, ast.span)?;
    if let Some(module) = &mut c.module {
        module.top_level_await = c.top_level_await;
    }
    Ok(JsProgram {
        module: c.module,
        source_url: url.into(),
        functions: c.functions,
        entry,
        source: Some(JsProgramSource {
            text: source.into(),
            spans: c.spans,
            lone_surrogates: crate::dynamic_source::active(),
        }),
    })
}
impl Compiler<'_> {
    fn err(&self, span: Span, message: impl Into<String>) -> Diagnostic {
        diagnostic(self.url, span, message)
    }
    fn empty(name: String, params: Vec<String>, strict: bool) -> JsFunction {
        JsFunction {
            name,
            params,
            parameter_plan: None,
            locals: vec![],
            lexicals: vec![],
            arrow: false,
            generator: false,
            async_function: false,
            code: vec![],
            register_count: 0,
            strict,
            locations: vec![],
        }
    }
    fn location(&self, span: Span) -> JsLocation {
        let start = (span.start as usize).min(self.source.len());
        let line = self
            .lines
            .partition_point(|&p| p <= start)
            .saturating_sub(1);
        let extra = |offset| {
            self.utf16_corrections[self
                .utf16_corrections
                .partition_point(|&(position, _)| position <= offset)
                .saturating_sub(1)]
            .1
        };
        let column = start - self.lines[line] - (extra(start) - extra(self.lines[line]));
        JsLocation {
            line: line as u32 + 1,
            column: column as u32 + 1,
        }
    }
    fn emit(&mut self, f: &mut FunctionBuilder, i: I, span: Span) -> R<usize> {
        if self.count >= self.limits.instructions {
            return Err(self.err(span, "JavaScript instruction limit exceeded"));
        }
        self.count += 1;
        let pc = f.function.code.len();
        f.function.code.push(i);
        f.function.locations.push(self.location(span));
        Ok(pc)
    }
    fn reg(&self, f: &mut FunctionBuilder, span: Span) -> R<u16> {
        let r = f.function.register_count;
        if r as usize >= self.limits.registers_per_function || r == u16::MAX {
            return Err(self.err(span, "JavaScript register limit exceeded"));
        }
        f.function.register_count += 1;
        Ok(r)
    }
    fn constant(&mut self, f: &mut FunctionBuilder, value: C, span: Span) -> R<u16> {
        let dst = self.reg(f, span)?;
        self.emit(f, I::Constant { dst, value }, span)?;
        Ok(dst)
    }
    fn text(&mut self, f: &mut FunctionBuilder, value: &str, span: Span) -> R<u16> {
        self.constant(
            f,
            C::String(crate::dynamic_source::units(value).into()),
            span,
        )
    }
    /// HasCallInTailPosition for the operand of a `return`: whether the last
    /// thing the expression evaluates is a call whose value it yields.
    fn has_tail_call(e: &Expression<'_>) -> bool {
        match e {
            Expression::ParenthesizedExpression(v) => Self::has_tail_call(&v.expression),
            Expression::ConditionalExpression(v) => {
                Self::has_tail_call(&v.consequent) || Self::has_tail_call(&v.alternate)
            }
            Expression::LogicalExpression(v) => Self::has_tail_call(&v.right),
            Expression::SequenceExpression(v) => {
                v.expressions.last().is_some_and(Self::has_tail_call)
            }
            Expression::CallExpression(v) => {
                !matches!(v.callee.get_inner_expression(), Expression::Super(_))
            }
            Expression::TaggedTemplateExpression(_) => true,
            _ => false,
        }
    }
    /// Emits `return e`. The VM makes a proper tail call of a call instruction
    /// that the Return of its own result follows directly. A strict function
    /// that neither suspends nor awaits therefore returns from each branch of
    /// a conditional, logical or comma operand that ends in a call, instead of
    /// joining the branches in one register first.
    fn return_value(&mut self, f: &mut FunctionBuilder, e: &Expression<'_>, span: Span) -> R<()> {
        let split = f.function.strict
            && !f.function.generator
            && !f.function.async_function
            && Self::has_tail_call(e);
        match e {
            Expression::ParenthesizedExpression(v) if split => {
                return self.return_value(f, &v.expression, span);
            }
            Expression::ConditionalExpression(v) if split => {
                let condition = self.expr(f, &v.test)?;
                let no = self.emit(
                    f,
                    I::JumpIfFalse {
                        condition,
                        target: 0,
                    },
                    span,
                )?;
                self.return_value(f, &v.consequent, span)?;
                Self::patch(f, no, f.function.code.len());
                return self.return_value(f, &v.alternate, span);
            }
            Expression::LogicalExpression(v) if split => {
                let left = self.expr(f, &v.left)?;
                match v.operator.as_str() {
                    "??" => {
                        // Only undefined and null select the right operand.
                        let keep = self.nullish_skip(f, left, span)?;
                        self.return_value(f, &v.right, span)?;
                        Self::patch(f, keep, f.function.code.len());
                    }
                    "&&" => {
                        let keep = self.emit(
                            f,
                            I::JumpIfFalse {
                                condition: left,
                                target: 0,
                            },
                            span,
                        )?;
                        self.return_value(f, &v.right, span)?;
                        Self::patch(f, keep, f.function.code.len());
                    }
                    "||" => {
                        let right = self.emit(
                            f,
                            I::JumpIfFalse {
                                condition: left,
                                target: 0,
                            },
                            span,
                        )?;
                        self.emit(f, I::Return { value: left }, span)?;
                        Self::patch(f, right, f.function.code.len());
                        return self.return_value(f, &v.right, span);
                    }
                    _ => return Err(self.err(span, "unsupported logical operator")),
                }
                self.emit(f, I::Return { value: left }, span)?;
                return Ok(());
            }
            Expression::SequenceExpression(v) if split => {
                let Some((last, effects)) = v.expressions.split_last() else {
                    return Err(self.err(span, "empty sequence expression"));
                };
                for e in effects {
                    self.expr(f, e)?;
                }
                return self.return_value(f, last, span);
            }
            _ => {}
        }
        let mut value = self.expr(f, e)?;
        if f.function.generator && f.function.async_function {
            // Async generator ReturnStatement awaits before creating
            // the return completion, including before any finally.
            let awaited = self.reg(f, span)?;
            self.emit(
                f,
                I::Await {
                    dst: awaited,
                    value,
                },
                span,
            )?;
            value = awaited;
        }
        self.emit(f, I::Return { value }, span)?;
        Ok(())
    }
    fn patch(f: &mut FunctionBuilder, pc: usize, target: usize) {
        match &mut f.function.code[pc] {
            I::Jump { target: t }
            | I::JumpIfFalse { target: t, .. }
            | I::PushCatch { target: t, .. }
            | I::PushFinally { target: t }
            | I::AbruptJump { target: t, .. }
            | I::RunFinally { resume: t } => *t = target,
            _ => unreachable!("jump patch"),
        }
    }
    fn body(
        &mut self,
        name: String,
        params: Vec<String>,
        body: &[Statement<'_>],
        strict: bool,
        span: Span,
    ) -> R<u32> {
        self.body_with_parameters(name, params, None, body, strict, span, false, false, false)
    }
    #[allow(clippy::too_many_arguments)]
    fn body_with_parameters(
        &mut self,
        name: String,
        params: Vec<String>,
        parameters: Option<&FormalParameters<'_>>,
        body: &[Statement<'_>],
        strict: bool,
        span: Span,
        arrow: bool,
        generator: bool,
        async_function: bool,
    ) -> R<u32> {
        if self.functions.len() >= self.limits.functions {
            return Err(self.err(span, "JavaScript function limit exceeded"));
        }
        let index = self.functions.len() as u32;
        self.functions
            .push(Self::empty(name.clone(), params.clone(), strict));
        let source = self
            .source_override
            .take()
            .or(parameters.is_some().then_some(span));
        self.spans.push(source.map(|span| (span.start, span.end)));
        let mut f = FunctionBuilder {
            function: Self::empty(name, params, strict),
            await_allowed: async_function,
            controls: vec![],
            scopes: 0,
            handlers: 0,
            completion: None,
            annex_blocked: BTreeMap::new(),
            annex_names: BTreeMap::new(),
            annex_declarations: BTreeMap::new(),
            chain_exits: Vec::new(),
            with_scratch: None,
            module_top: false,
        };
        f.function.arrow = arrow;
        f.function.generator = generator;
        f.function.async_function = async_function;
        let module_entry = self.module.is_some() && f.function.name == module_records::ENTRY;
        if module_entry {
            f.await_allowed = true;
            f.module_top = true;
        }
        if let Some(parameters) = parameters {
            let (names, plan) = self.parameter_metadata(parameters, body)?;
            f.function.params = names;
            f.function.parameter_plan = plan;
            self.parameter_prologue(&mut f, parameters)?;
        }
        f.function.lexicals = self.lexicals(body)?;
        let blocked: Vec<_> = f
            .function
            .params
            .iter()
            .cloned()
            .chain(
                f.function
                    .lexicals
                    .iter()
                    .map(|binding| binding.name.clone()),
            )
            .collect();
        Self::push_annex_blocked(&mut f, &blocked);
        for s in body {
            self.hoist(&mut f, s, true)?;
        }
        if generator {
            // EvaluateGeneratorBody performs FDI at the call, then suspends
            // before evaluating any authored body statement. Parameter defaults
            // and binding failures must therefore precede this boundary.
            self.emit(&mut f, I::GeneratorStart, span)?;
        }
        if f.function.name == "<script>" {
            f.completion = Some(self.constant(&mut f, self.script_completion.clone(), span)?);
        }
        for s in body {
            self.statement(&mut f, s, &[])?;
        }
        let value = if let Some(value) = f.completion {
            value
        } else {
            self.constant(&mut f, C::Undefined, span)?
        };
        self.emit(&mut f, I::Return { value }, span)?;
        if module_entry {
            f.function.async_function = self.top_level_await;
        }
        self.functions[index as usize] = f.function;
        Ok(index)
    }
    fn function(&mut self, parent: &FunctionBuilder, f: &Function<'_>) -> R<u32> {
        let body = f
            .body
            .as_ref()
            .ok_or_else(|| self.err(f.span, "function body is required"))?;
        let strict = parent.function.strict
            || body
                .directives
                .iter()
                .any(|d| d.directive.as_str() == "use strict");
        self.body_with_parameters(
            f.id.as_ref()
                .map_or_else(String::new, |id| id.name.to_string()),
            vec![],
            Some(&f.params),
            &body.statements,
            strict,
            f.span,
            false,
            f.generator,
            f.r#async,
        )
    }
    fn declare(&mut self, f: &mut FunctionBuilder, name: String, span: Span) -> R<()> {
        if !f.function.locals.contains(&name) {
            f.function.locals.push(name.clone());
            self.emit(f, I::DeclareName { name }, span)?;
        }
        Ok(())
    }
    fn variable(
        &mut self,
        f: &mut FunctionBuilder,
        d: &VariableDeclaration<'_>,
        hoist: bool,
    ) -> R<()> {
        if matches!(
            d.kind,
            VariableDeclarationKind::Using | VariableDeclarationKind::AwaitUsing
        ) {
            return Err(self.err(
                d.span,
                "using and await using declarations are not supported yet",
            ));
        }
        let lexical = d.kind != VariableDeclarationKind::Var;
        if hoist && lexical {
            return Ok(());
        }
        for item in &d.declarations {
            if hoist {
                for name in self.bound_names(&item.id)? {
                    self.declare(f, name, item.span)?;
                }
            } else if lexical {
                let src = if let Some(expr) = &item.init {
                    if let BindingPattern::BindingIdentifier(id) = &item.id {
                        self.named_initializer(f, expr, id.name.as_str())?
                    } else {
                        self.expr(f, expr)?
                    }
                } else {
                    self.constant(f, C::Undefined, item.span)?
                };
                self.binding(f, &item.id, src, true)?;
            } else if let Some(expr) = &item.init
                && self.with_depth > 0
                && let BindingPattern::BindingIdentifier(id) = &item.id
            {
                // The binding is resolved before its initializer runs.
                let place = self.name_place(f, id.name.as_str(), id.span)?;
                let src = self.named_initializer(f, expr, id.name.as_str())?;
                self.store(f, place, src, id.span)?;
            } else if let Some(expr) = &item.init {
                let src = if let BindingPattern::BindingIdentifier(id) = &item.id {
                    self.named_initializer(f, expr, id.name.as_str())?
                } else {
                    self.expr(f, expr)?
                };
                self.binding(f, &item.id, src, false)?;
            }
        }
        Ok(())
    }
    fn lexical_declaration(
        &self,
        declaration: &VariableDeclaration<'_>,
    ) -> R<Vec<JsLexicalBinding>> {
        if matches!(
            declaration.kind,
            VariableDeclarationKind::Using | VariableDeclarationKind::AwaitUsing
        ) {
            return Err(self.err(
                declaration.span,
                "using and await using declarations are not supported yet",
            ));
        }
        if declaration.kind == VariableDeclarationKind::Var {
            return Ok(Vec::new());
        }
        let mut bindings = Vec::new();
        for item in &declaration.declarations {
            bindings.extend(
                self.bound_names(&item.id)?
                    .into_iter()
                    .map(|name| JsLexicalBinding {
                        name,
                        mutable: declaration.kind == VariableDeclarationKind::Let,
                    }),
            );
        }
        Ok(bindings)
    }
    fn lexicals(&self, body: &[Statement<'_>]) -> R<Vec<JsLexicalBinding>> {
        let mut bindings = Vec::new();
        for statement in body {
            if let Statement::VariableDeclaration(declaration) = statement {
                bindings.extend(self.lexical_declaration(declaration)?);
            } else if let Statement::ClassDeclaration(class) = statement {
                let id = class
                    .id
                    .as_ref()
                    .ok_or_else(|| self.err(class.span, "class declaration needs a name"))?;
                bindings.push(JsLexicalBinding {
                    name: id.name.to_string(),
                    mutable: true,
                });
            } else {
                bindings.extend(self.export_lexicals(statement)?);
            }
        }
        Ok(bindings)
    }
    fn enter_lexicals(
        &mut self,
        f: &mut FunctionBuilder,
        bindings: Vec<JsLexicalBinding>,
        span: Span,
    ) -> R<bool> {
        if bindings.is_empty() {
            return Ok(false);
        }
        if f.scopes >= 256 {
            return Err(self.err(span, "lexical scope depth exceeded"));
        }
        self.emit(f, I::EnterLexicalScope { bindings }, span)?;
        f.scopes += 1;
        Ok(true)
    }
    fn leave_lexicals(&mut self, f: &mut FunctionBuilder, entered: bool, span: Span) -> R<()> {
        if entered {
            self.emit(f, I::ExitScope, span)?;
            f.scopes -= 1;
        }
        Ok(())
    }
    fn block(&mut self, f: &mut FunctionBuilder, body: &[Statement<'_>], span: Span) -> R<()> {
        let entered = self.enter_lexicals(f, self.block_bindings(body)?, span)?;
        self.block_initializers(f, body, &mut BTreeSet::new())?;
        for statement in body {
            self.statement(f, statement, &[])?;
        }
        self.leave_lexicals(f, entered, span)
    }
    fn arrow(&mut self, parent: &FunctionBuilder, arrow: &ArrowFunctionExpression<'_>) -> R<u32> {
        if let ArrowFunctionBody::FunctionBody(body) = &arrow.body {
            let strict = parent.function.strict
                || body
                    .directives
                    .iter()
                    .any(|directive| directive.directive.as_str() == "use strict");
            return self.body_with_parameters(
                String::new(),
                vec![],
                Some(&arrow.params),
                &body.statements,
                strict,
                arrow.span,
                true,
                false,
                arrow.r#async,
            );
        }
        if self.functions.len() >= self.limits.functions {
            return Err(self.err(arrow.span, "JavaScript function limit exceeded"));
        }
        let index = self.functions.len() as u32;
        let (params, plan) = self.parameter_metadata(&arrow.params, &[])?;
        self.functions.push(Self::empty(
            String::new(),
            params.clone(),
            parent.function.strict,
        ));
        self.spans.push(Some((arrow.span.start, arrow.span.end)));
        let mut builder = FunctionBuilder {
            function: Self::empty(String::new(), params, parent.function.strict),
            await_allowed: arrow.r#async,
            controls: Vec::new(),
            scopes: 0,
            handlers: 0,
            completion: None,
            annex_blocked: BTreeMap::new(),
            annex_names: BTreeMap::new(),
            annex_declarations: BTreeMap::new(),
            chain_exits: Vec::new(),
            with_scratch: None,
            module_top: false,
        };
        builder.function.arrow = true;
        builder.function.async_function = arrow.r#async;
        builder.function.parameter_plan = plan;
        self.parameter_prologue(&mut builder, &arrow.params)?;
        let expression = arrow
            .body
            .as_expression()
            .ok_or_else(|| self.err(arrow.span, "unsupported arrow body"))?;
        self.return_value(&mut builder, expression, arrow.span)?;
        self.functions[index as usize] = builder.function;
        Ok(index)
    }
    fn hoist(&mut self, f: &mut FunctionBuilder, s: &Statement<'_>, body_level: bool) -> R<()> {
        self.depth += 1;
        if self.depth > self.limits.lowering_depth {
            return Err(self.err(s.span(), "JavaScript lowering depth limit exceeded"));
        }
        let result = self.hoist_inner(f, s, body_level);
        self.depth -= 1;
        result
    }
    fn hoist_inner(
        &mut self,
        f: &mut FunctionBuilder,
        s: &Statement<'_>,
        body_level: bool,
    ) -> R<()> {
        match s {
            Statement::VariableDeclaration(v) => self.variable(f, v, true)?,
            Statement::FunctionDeclaration(fun) if body_level && f.module_top => {
                self.module_function(f, fun)?
            }
            Statement::ExportDeclaration(export) => match &export.declaration {
                Declaration::VariableDeclaration(v) => self.variable(f, v, true)?,
                Declaration::FunctionDeclaration(fun) => self.module_function(f, fun)?,
                _ => {}
            },
            Statement::ExportDefaultDeclaration(export) => {
                if let ExportDefaultDeclarationKind::FunctionDeclaration(fun) = &export.declaration
                {
                    self.module_function(f, fun)?;
                }
            }
            Statement::FunctionDeclaration(fun) => {
                if body_level {
                    let name = self.function_name(fun)?;
                    self.declare(f, name.clone(), fun.span)?;
                    let function = self.function(f, fun)?;
                    let dst = self.reg(f, fun.span)?;
                    self.emit(f, I::Closure { dst, function }, fun.span)?;
                    self.emit(f, I::DeclareFunction { name, src: dst }, fun.span)?;
                } else {
                    self.annex_declaration(f, fun)?;
                }
            }
            Statement::BlockStatement(v) => self.hoist_block(f, &[&v.body])?,
            Statement::IfStatement(v) => {
                self.hoist(f, &v.consequent, false)?;
                if let Some(s) = &v.alternate {
                    self.hoist(f, s, false)?;
                }
            }
            Statement::WhileStatement(v) => self.hoist(f, &v.body, false)?,
            Statement::WithStatement(v) => self.hoist(f, &v.body, false)?,
            Statement::DoWhileStatement(v) => self.hoist(f, &v.body, false)?,
            Statement::ForStatement(v) => {
                let mut names = Vec::new();
                if let Some(ForStatementInit::VariableDeclaration(d)) = &v.init {
                    self.variable(f, d, true)?;
                    names = self
                        .lexical_declaration(d)?
                        .into_iter()
                        .map(|binding| binding.name)
                        .collect();
                }
                Self::push_annex_blocked(f, &names);
                self.hoist(f, &v.body, false)?;
                Self::pop_annex_blocked(f, &names);
            }
            Statement::ForInStatement(v) => {
                let mut names = Vec::new();
                if let ForStatementLeft::VariableDeclaration(d) = &v.left {
                    self.variable(f, d, true)?;
                    names = self
                        .lexical_declaration(d)?
                        .into_iter()
                        .map(|binding| binding.name)
                        .collect();
                }
                Self::push_annex_blocked(f, &names);
                self.hoist(f, &v.body, false)?;
                Self::pop_annex_blocked(f, &names);
            }
            Statement::ForOfStatement(v) => {
                let mut names = Vec::new();
                if let ForStatementLeft::VariableDeclaration(d) = &v.left {
                    self.variable(f, d, true)?;
                    names = self
                        .lexical_declaration(d)?
                        .into_iter()
                        .map(|binding| binding.name)
                        .collect();
                }
                Self::push_annex_blocked(f, &names);
                self.hoist(f, &v.body, false)?;
                Self::pop_annex_blocked(f, &names);
            }
            Statement::LabeledStatement(v) => self.hoist(f, &v.body, body_level)?,
            Statement::SwitchStatement(v) => {
                let bodies: Vec<&[Statement<'_>]> = v
                    .cases
                    .iter()
                    .map(|case| case.consequent.as_slice())
                    .collect();
                self.hoist_block(f, &bodies)?;
            }
            Statement::TryStatement(v) => {
                self.hoist_block(f, &[&v.block.body])?;
                if let Some(c) = &v.handler {
                    let names = if let Some(parameter) = &c.param {
                        if matches!(parameter.pattern, BindingPattern::BindingIdentifier(_)) {
                            Vec::new()
                        } else {
                            self.bound_names(&parameter.pattern)?
                        }
                    } else {
                        Vec::new()
                    };
                    // Unlike the Annex B simple-catch exception, a pattern
                    // binding conflicts with a var bridge of the same name.
                    Self::push_annex_blocked(f, &names);
                    self.hoist_block(f, &[&c.body.body])?;
                    Self::pop_annex_blocked(f, &names);
                }
                if let Some(finalizer) = &v.finalizer {
                    self.hoist_block(f, &[&finalizer.body])?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn control(f: &mut FunctionBuilder, labels: &[&str], is_loop: bool, unlabeled_break: bool) {
        f.controls.push(Control {
            labels: labels.iter().map(|s| (*s).to_owned()).collect(),
            is_loop,
            unlabeled_break,
            breaks: vec![],
            continues: vec![],
            break_scopes: f.scopes,
            break_handlers: f.handlers,
            continue_scopes: f.scopes,
            continue_handlers: f.handlers,
        });
    }
    fn finish_control(f: &mut FunctionBuilder, continue_at: usize) {
        let c = f.controls.pop().expect("control frame");
        let end = f.function.code.len();
        for pc in c.breaks {
            Self::patch(f, pc, end);
        }
        for pc in c.continues {
            Self::patch(f, pc, continue_at);
        }
    }
    fn flow(
        &mut self,
        f: &mut FunctionBuilder,
        label: Option<&str>,
        continuation: bool,
        span: Span,
    ) -> R<()> {
        let index = f
            .controls
            .iter()
            .rposition(|c| {
                (if continuation {
                    c.is_loop
                } else {
                    label.is_some() || c.unlabeled_break
                }) && label.is_none_or(|l| c.labels.iter().any(|name| name == l))
            })
            .ok_or_else(|| self.err(span, "no matching break/continue target"))?;
        let control = &f.controls[index];
        let (scopes, handlers) = if continuation {
            (control.continue_scopes, control.continue_handlers)
        } else {
            (control.break_scopes, control.break_handlers)
        };
        let pc = self.emit(
            f,
            I::AbruptJump {
                target: 0,
                handler_depth: handlers as u16,
                scope_depth: scopes as u16,
            },
            span,
        )?;
        if continuation {
            f.controls[index].continues.push(pc);
        } else {
            f.controls[index].breaks.push(pc);
        }
        Ok(())
    }
    fn statement(&mut self, f: &mut FunctionBuilder, s: &Statement<'_>, labels: &[&str]) -> R<()> {
        self.depth += 1;
        if self.depth > self.limits.lowering_depth {
            return Err(self.err(s.span(), "JavaScript lowering depth limit exceeded"));
        }
        let result = self.statement_inner(f, s, labels);
        self.depth -= 1;
        result
    }
    fn statement_inner(
        &mut self,
        f: &mut FunctionBuilder,
        s: &Statement<'_>,
        labels: &[&str],
    ) -> R<()> {
        let span = s.span();
        if matches!(
            s,
            Statement::IfStatement(_)
                | Statement::WhileStatement(_)
                | Statement::DoWhileStatement(_)
                | Statement::ForStatement(_)
                | Statement::ForInStatement(_)
                | Statement::ForOfStatement(_)
                | Statement::SwitchStatement(_)
                | Statement::TryStatement(_)
                | Statement::WithStatement(_)
        ) && let Some(dst) = f.completion
        {
            self.emit(
                f,
                I::Constant {
                    dst,
                    value: C::Undefined,
                },
                span,
            )?;
        }
        match s {
            // Imports and re-exports are the module's tables; they run no code.
            Statement::ImportDeclaration(_)
            | Statement::ExportNamedDeclaration(_)
            | Statement::ExportFromDeclaration(_)
            | Statement::ExportAllDeclaration(_)
                if f.module_top => {}
            Statement::ExportDeclaration(export) if f.module_top => match &export.declaration {
                Declaration::VariableDeclaration(v) => self.variable(f, v, false)?,
                Declaration::FunctionDeclaration(_) => {}
                Declaration::ClassDeclaration(class) => self.class_declaration(f, class, span)?,
                _ => return Err(self.err(span, "unsupported export declaration")),
            },
            Statement::ExportDefaultDeclaration(export) if f.module_top => {
                self.export_default(f, export)?
            }
            Statement::ImportDeclaration(_)
            | Statement::ExportNamedDeclaration(_)
            | Statement::ExportFromDeclaration(_)
            | Statement::ExportDeclaration(_)
            | Statement::ExportDefaultDeclaration(_)
            | Statement::ExportAllDeclaration(_) => {
                return Err(self.err(span, "module declarations outside a module body"));
            }
            Statement::EmptyStatement(_) | Statement::DebuggerStatement(_) => {}
            Statement::FunctionDeclaration(function) => {
                self.evaluate_function_declaration(f, function)?
            }
            Statement::ExpressionStatement(v) => {
                let src = self.expr(f, &v.expression)?;
                if let Some(dst) = f.completion {
                    self.emit(f, I::Move { dst, src }, span)?;
                }
            }
            Statement::VariableDeclaration(v) => self.variable(f, v, false)?,
            Statement::ClassDeclaration(class) => self.class_declaration(f, class, span)?,
            Statement::BlockStatement(v) => {
                if !labels.is_empty() {
                    Self::control(f, labels, false, false);
                }
                self.block(f, &v.body, span)?;
                if !labels.is_empty() {
                    Self::finish_control(f, 0);
                }
            }
            Statement::IfStatement(v) => {
                let condition = self.expr(f, &v.test)?;
                let no = self.emit(
                    f,
                    I::JumpIfFalse {
                        condition,
                        target: 0,
                    },
                    span,
                )?;
                self.statement_clause(f, &v.consequent)?;
                let end = self.emit(f, I::Jump { target: 0 }, span)?;
                Self::patch(f, no, f.function.code.len());
                if let Some(s) = &v.alternate {
                    self.statement_clause(f, s)?;
                }
                Self::patch(f, end, f.function.code.len());
            }
            Statement::WhileStatement(v) => {
                Self::control(f, labels, true, true);
                let start = f.function.code.len();
                let condition = self.expr(f, &v.test)?;
                let end = self.emit(
                    f,
                    I::JumpIfFalse {
                        condition,
                        target: 0,
                    },
                    span,
                )?;
                self.statement(f, &v.body, &[])?;
                self.emit(f, I::Jump { target: start }, span)?;
                Self::patch(f, end, f.function.code.len());
                Self::finish_control(f, start);
            }
            Statement::DoWhileStatement(v) => {
                Self::control(f, labels, true, true);
                let start = f.function.code.len();
                self.statement(f, &v.body, &[])?;
                let next = f.function.code.len();
                let condition = self.expr(f, &v.test)?;
                let end = self.emit(
                    f,
                    I::JumpIfFalse {
                        condition,
                        target: 0,
                    },
                    span,
                )?;
                self.emit(f, I::Jump { target: start }, span)?;
                Self::patch(f, end, f.function.code.len());
                Self::finish_control(f, next);
            }
            Statement::ForStatement(v) => {
                let bindings =
                    if let Some(ForStatementInit::VariableDeclaration(declaration)) = &v.init {
                        self.lexical_declaration(declaration)?
                    } else {
                        Vec::new()
                    };
                let iteration_names = bindings
                    .iter()
                    .filter(|binding| binding.mutable)
                    .map(|binding| binding.name.clone())
                    .collect::<Vec<_>>();
                let entered = self.enter_lexicals(f, bindings, span)?;
                if let Some(init) = &v.init {
                    if let ForStatementInit::VariableDeclaration(d) = init {
                        self.variable(f, d, false)?;
                    } else if let Some(e) = init.as_expression() {
                        self.expr(f, e)?;
                    }
                }
                if !iteration_names.is_empty() {
                    self.emit(
                        f,
                        I::CloneScope {
                            names: iteration_names.clone(),
                        },
                        span,
                    )?;
                }
                Self::control(f, labels, true, true);
                let start = f.function.code.len();
                let end = if let Some(test) = &v.test {
                    let condition = self.expr(f, test)?;
                    Some(self.emit(
                        f,
                        I::JumpIfFalse {
                            condition,
                            target: 0,
                        },
                        span,
                    )?)
                } else {
                    None
                };
                self.statement(f, &v.body, &[])?;
                let next = f.function.code.len();
                if !iteration_names.is_empty() {
                    self.emit(
                        f,
                        I::CloneScope {
                            names: iteration_names,
                        },
                        span,
                    )?;
                }
                if let Some(update) = &v.update {
                    self.expr(f, update)?;
                }
                self.emit(f, I::Jump { target: start }, span)?;
                if let Some(end) = end {
                    Self::patch(f, end, f.function.code.len());
                }
                Self::finish_control(f, next);
                self.leave_lexicals(f, entered, span)?;
            }
            Statement::ForInStatement(v) => {
                let bindings = if let ForStatementLeft::VariableDeclaration(declaration) = &v.left {
                    self.lexical_declaration(declaration)?
                } else {
                    Vec::new()
                };
                // Annex B.3.5: a sloppy `for (var a = init in object)` evaluates
                // and assigns its initializer once, before the object.
                if let ForStatementLeft::VariableDeclaration(declaration) = &v.left
                    && declaration.kind == VariableDeclarationKind::Var
                    && declaration
                        .declarations
                        .iter()
                        .any(|item| item.init.is_some())
                {
                    self.variable(f, declaration, false)?;
                }
                let rhs_scope = self.enter_lexicals(f, bindings.clone(), span)?;
                let object = self.expr(f, &v.right)?;
                self.leave_lexicals(f, rhs_scope, span)?;
                let keys = self.reg(f, span)?;
                self.emit(f, I::ForInKeys { dst: keys, object }, span)?;
                let index = self.constant(f, C::Number(0.0), span)?;
                let one = self.constant(f, C::Number(1.0), span)?;
                let length_key = self.text(f, "length", span)?;
                let length = self.reg(f, span)?;
                self.emit(
                    f,
                    I::GetProperty {
                        dst: length,
                        object: keys,
                        key: length_key,
                    },
                    span,
                )?;
                Self::control(f, labels, true, true);
                let start = f.function.code.len();
                let condition = self.reg(f, span)?;
                self.emit(
                    f,
                    I::Binary {
                        dst: condition,
                        op: B::Less,
                        left: index,
                        right: length,
                    },
                    span,
                )?;
                let end = self.emit(
                    f,
                    I::JumpIfFalse {
                        condition,
                        target: 0,
                    },
                    span,
                )?;
                let key = self.reg(f, span)?;
                self.emit(
                    f,
                    I::GetProperty {
                        dst: key,
                        object: keys,
                        key: index,
                    },
                    span,
                )?;
                // A key deleted since the keys were collected is not visited.
                let present = self.reg(f, span)?;
                self.emit(
                    f,
                    I::ForInPresent {
                        dst: present,
                        object,
                        key,
                    },
                    span,
                )?;
                let skip = self.emit(
                    f,
                    I::JumpIfFalse {
                        condition: present,
                        target: 0,
                    },
                    span,
                )?;
                let iteration = self.enter_lexicals(f, bindings.clone(), span)?;
                match &v.left {
                    ForStatementLeft::VariableDeclaration(d) if d.declarations.len() == 1 => {
                        self.binding(
                            f,
                            &d.declarations[0].id,
                            key,
                            d.kind != VariableDeclarationKind::Var,
                        )?;
                    }
                    left => self.assignment_pattern(
                        f,
                        left.as_assignment_target()
                            .ok_or_else(|| self.err(span, "unsupported for-in target"))?,
                        key,
                    )?,
                }
                self.statement(f, &v.body, &[])?;
                self.leave_lexicals(f, iteration, span)?;
                let next = f.function.code.len();
                Self::patch(f, skip, next);
                self.emit(
                    f,
                    I::Binary {
                        dst: index,
                        op: B::Add,
                        left: index,
                        right: one,
                    },
                    span,
                )?;
                self.emit(f, I::Jump { target: start }, span)?;
                Self::patch(f, end, f.function.code.len());
                Self::finish_control(f, next);
            }
            Statement::ForOfStatement(v) => {
                if v.r#await && !f.await_allowed {
                    return Err(self.err(
                        span,
                        "for-await-of outside an async function is unsupported",
                    ));
                }
                if v.r#await && f.module_top {
                    self.top_level_await = true;
                }
                let bindings = if let ForStatementLeft::VariableDeclaration(declaration) = &v.left {
                    self.lexical_declaration(declaration)?
                } else {
                    Vec::new()
                };
                // The lexical head is uninitialized during RHS evaluation, but
                // iterator acquisition runs in the enclosing environment.
                let rhs_scope = self.enter_lexicals(f, bindings.clone(), span)?;
                let iterable = self.expr(f, &v.right)?;
                self.leave_lexicals(f, rhs_scope, span)?;
                let iterator = self.reg(f, span)?;
                self.emit(
                    f,
                    if v.r#await {
                        I::GetAsyncIterator {
                            dst: iterator,
                            value: iterable,
                        }
                    } else {
                        I::GetIterator {
                            dst: iterator,
                            value: iterable,
                        }
                    },
                    v.right.span(),
                )?;
                let start = f.function.code.len();
                let available = self.reg(f, span)?;
                self.emit(
                    f,
                    if v.r#await {
                        I::AsyncIteratorStep {
                            dst: available,
                            iterator,
                        }
                    } else {
                        I::IteratorStep {
                            dst: available,
                            iterator,
                        }
                    },
                    span,
                )?;
                let end = self.emit(
                    f,
                    I::JumpIfFalse {
                        condition: available,
                        target: 0,
                    },
                    span,
                )?;
                let value = self.reg(f, span)?;
                self.emit(
                    f,
                    I::IteratorValue {
                        dst: value,
                        iterator,
                    },
                    span,
                )?;

                // Stepping failures never close. Only target evaluation,
                // assignment/binding and the loop body are protected.
                let finalizer = self.emit(f, I::PushFinally { target: 0 }, span)?;
                f.handlers += 1;
                Self::control(f, labels, true, true);
                f.controls
                    .last_mut()
                    .expect("for-of control")
                    .break_handlers -= 1;
                let iteration = self.enter_lexicals(f, bindings.clone(), span)?;
                match &v.left {
                    ForStatementLeft::VariableDeclaration(d) if d.declarations.len() == 1 => {
                        self.binding(
                            f,
                            &d.declarations[0].id,
                            value,
                            d.kind != VariableDeclarationKind::Var,
                        )?;
                    }
                    left => self.assignment_pattern(
                        f,
                        left.as_assignment_target()
                            .ok_or_else(|| self.err(span, "unsupported for-of target"))?,
                        value,
                    )?,
                }
                self.statement(f, &v.body, &[])?;
                self.leave_lexicals(f, iteration, span)?;
                // A same-loop continue keeps the handler while discarding the
                // iteration scope, then removes it here without calling return.
                let next = f.function.code.len();
                self.emit(f, I::PopFinally, span)?;
                self.emit(f, I::Jump { target: start }, span)?;
                Self::patch(f, finalizer, f.function.code.len());
                self.emit(
                    f,
                    if v.r#await {
                        I::AsyncIteratorClose { iterator }
                    } else {
                        I::IteratorClose { iterator }
                    },
                    span,
                )?;
                self.emit(f, I::EndFinally, span)?;
                f.handlers -= 1;
                Self::patch(f, end, f.function.code.len());
                Self::finish_control(f, next);
            }
            Statement::BreakStatement(v) => {
                self.flow(f, v.label.as_ref().map(|v| v.name.as_str()), false, span)?
            }
            Statement::ContinueStatement(v) => {
                self.flow(f, v.label.as_ref().map(|v| v.name.as_str()), true, span)?
            }
            Statement::LabeledStatement(v) => {
                let mut aliases = labels.to_vec();
                aliases.push(v.label.name.as_str());
                let mut body = &v.body;
                while let Statement::LabeledStatement(nested) = body {
                    aliases.push(nested.label.name.as_str());
                    body = &nested.body;
                }
                if matches!(
                    body,
                    Statement::WhileStatement(_)
                        | Statement::DoWhileStatement(_)
                        | Statement::ForStatement(_)
                        | Statement::ForInStatement(_)
                        | Statement::ForOfStatement(_)
                        | Statement::SwitchStatement(_)
                        | Statement::BlockStatement(_)
                        | Statement::WithStatement(_)
                ) {
                    self.statement(f, body, &aliases)?;
                } else {
                    Self::control(f, &aliases, false, false);
                    self.statement(f, body, &[])?;
                    Self::finish_control(f, 0);
                }
            }
            Statement::ReturnStatement(v) => {
                if let Some(e) = &v.argument {
                    self.return_value(f, e, span)?;
                } else {
                    let value = self.constant(f, C::Undefined, span)?;
                    self.emit(f, I::Return { value }, span)?;
                }
            }
            Statement::ThrowStatement(v) => {
                let value = self.expr(f, &v.argument)?;
                self.emit(f, I::Throw { value }, span)?;
            }
            Statement::TryStatement(v) => {
                let finalizer = if v.finalizer.is_some() {
                    let pc = self.emit(f, I::PushFinally { target: 0 }, span)?;
                    f.handlers += 1;
                    Some(pc)
                } else {
                    None
                };
                let catch = if v.handler.is_some() {
                    let register = self.reg(f, span)?;
                    let pc = self.emit(
                        f,
                        I::PushCatch {
                            target: 0,
                            register,
                        },
                        span,
                    )?;
                    f.handlers += 1;
                    Some((pc, register))
                } else {
                    None
                };
                self.block(f, &v.block.body, v.block.span)?;
                if let Some((catch, register)) = catch {
                    self.emit(f, I::PopCatch, span)?;
                    f.handlers -= 1;
                    let end = self.emit(f, I::Jump { target: 0 }, span)?;
                    Self::patch(f, catch, f.function.code.len());
                    if let Some(dst) = f.completion {
                        self.emit(
                            f,
                            I::Constant {
                                dst,
                                value: C::Undefined,
                            },
                            span,
                        )?;
                    }
                    let handler = v.handler.as_ref().expect("catch handler");
                    let simple_name = handler.param.as_ref().and_then(|parameter| {
                        if let BindingPattern::BindingIdentifier(id) = &parameter.pattern {
                            Some(id.name.to_string())
                        } else {
                            None
                        }
                    });
                    let entered = if let Some(name) = simple_name {
                        // Retain the existing Annex B simple-catch var/eval
                        // treatment; pattern catch cells instead begin in TDZ.
                        self.emit(
                            f,
                            I::EnterScope {
                                names: vec![name.clone()],
                            },
                            handler.span,
                        )?;
                        f.scopes += 1;
                        self.emit(
                            f,
                            I::SetName {
                                name,
                                src: register,
                            },
                            handler.span,
                        )?;
                        true
                    } else {
                        let bindings = if let Some(parameter) = &handler.param {
                            self.bound_names(&parameter.pattern)?
                                .into_iter()
                                .map(|name| JsLexicalBinding {
                                    name,
                                    mutable: true,
                                })
                                .collect()
                        } else {
                            Vec::new()
                        };
                        let entered = self.enter_lexicals(f, bindings, handler.span)?;
                        if let Some(parameter) = &handler.param {
                            self.binding(f, &parameter.pattern, register, true)?;
                        }
                        entered
                    };
                    self.block(f, &handler.body.body, handler.body.span)?;
                    self.leave_lexicals(f, entered, handler.span)?;
                    Self::patch(f, end, f.function.code.len());
                }
                if let Some(finalizer) = finalizer {
                    let resume = self.emit(f, I::RunFinally { resume: 0 }, span)?;
                    Self::patch(f, finalizer, f.function.code.len());
                    let body = v.finalizer.as_ref().expect("finally body");
                    // A normally completed finally never replaces the try/catch
                    // completion value. Abrupt exits skip this restoration and
                    // replace the VM's pending completion instead.
                    let saved = if let Some(src) = f.completion {
                        let dst = self.reg(f, body.span)?;
                        self.emit(f, I::Move { dst, src }, body.span)?;
                        self.emit(
                            f,
                            I::Constant {
                                dst: src,
                                value: C::Undefined,
                            },
                            body.span,
                        )?;
                        Some((src, dst))
                    } else {
                        None
                    };
                    // The VM replaces the registered finally with an active
                    // completion marker: its handler depth remains unchanged.
                    self.block(f, &body.body, body.span)?;
                    if let Some((dst, src)) = saved {
                        self.emit(f, I::Move { dst, src }, body.span)?;
                    }
                    self.emit(f, I::EndFinally, body.span)?;
                    f.handlers -= 1;
                    Self::patch(f, resume, f.function.code.len());
                }
            }
            Statement::SwitchStatement(v) => {
                let value = self.expr(f, &v.discriminant)?;
                Self::control(f, labels, false, true);
                let mut bindings = Vec::new();
                for case in &v.cases {
                    bindings.extend(self.block_bindings(&case.consequent)?);
                }
                let mut names = BTreeSet::new();
                bindings.retain(|binding| names.insert(binding.name.clone()));
                let entered = self.enter_lexicals(f, bindings, span)?;
                let mut initialized = BTreeSet::new();
                for case in &v.cases {
                    self.block_initializers(f, &case.consequent, &mut initialized)?;
                }
                let mut branches = vec![];
                let mut default = None;
                for (index, case) in v.cases.iter().enumerate() {
                    if let Some(test) = &case.test {
                        let right = self.expr(f, test)?;
                        let condition = self.reg(f, case.span)?;
                        self.emit(
                            f,
                            I::Binary {
                                dst: condition,
                                op: B::StrictEqual,
                                left: value,
                                right,
                            },
                            case.span,
                        )?;
                        let no = self.emit(
                            f,
                            I::JumpIfFalse {
                                condition,
                                target: 0,
                            },
                            case.span,
                        )?;
                        branches.push((index, self.emit(f, I::Jump { target: 0 }, case.span)?));
                        Self::patch(f, no, f.function.code.len());
                    } else {
                        default = Some(index);
                    }
                }
                let fallback = self.emit(f, I::Jump { target: 0 }, span)?;
                for (index, case) in v.cases.iter().enumerate() {
                    for &(which, pc) in &branches {
                        if which == index {
                            Self::patch(f, pc, f.function.code.len());
                        }
                    }
                    if default == Some(index) {
                        Self::patch(f, fallback, f.function.code.len());
                    }
                    for s in &case.consequent {
                        self.statement(f, s, &[])?;
                    }
                }
                if default.is_none() {
                    Self::patch(f, fallback, f.function.code.len());
                }
                self.leave_lexicals(f, entered, span)?;
                Self::finish_control(f, 0);
            }
            Statement::WithStatement(v) => self.with_statement(f, v, labels)?,
            _ => return Err(self.err(span, "unsupported JavaScript statement")),
        }
        Ok(())
    }
    fn prepare_reference(
        &mut self,
        f: &mut FunctionBuilder,
        place: &mut Place,
        span: Span,
    ) -> R<()> {
        let (base, key, prepared) = match place {
            Place::Name(_) | Place::With { .. } | Place::Private { .. } => return Ok(()),
            Place::Property {
                object,
                key,
                prepared,
            } => (*object, *key, prepared),
            Place::Super {
                base,
                key,
                prepared,
                ..
            } => (*base, *key, prepared),
        };
        if !*prepared {
            // ES2025 GetValue/PutValue first reject a nullish reference base,
            // then convert and cache the referenced name. A simple assignment
            // therefore converts after its RHS; a compound assignment converts
            // at its earlier GetValue and reuses the same key for PutValue.
            self.emit(f, I::RequireObjectCoercible { value: base }, span)?;
            self.emit(
                f,
                I::ToPropertyKey {
                    dst: key,
                    value: key,
                },
                span,
            )?;
            *prepared = true;
        }
        Ok(())
    }
    fn load(&mut self, f: &mut FunctionBuilder, place: &mut Place, span: Span) -> R<u16> {
        if let Place::With { base, key, name } = place {
            return self.with_load(f, (*base, *key, name.as_str()), false, span);
        }
        self.prepare_reference(f, place, span)?;
        let dst = self.reg(f, span)?;
        self.emit(
            f,
            match place {
                Place::Name(name) => I::GetName {
                    dst,
                    name: name.clone(),
                },
                Place::With { .. } => unreachable!("with places load through with_load"),
                Place::Private { object, name } => I::PrivateGet {
                    dst,
                    object: *object,
                    name: name.clone(),
                },
                Place::Property { object, key, .. } => I::GetProperty {
                    dst,
                    object: *object,
                    key: *key,
                },
                Place::Super {
                    base,
                    receiver,
                    key,
                    ..
                } => I::SuperGet {
                    dst,
                    base: *base,
                    receiver: *receiver,
                    key: *key,
                },
            },
            span,
        )?;
        Ok(dst)
    }
    fn store(
        &mut self,
        f: &mut FunctionBuilder,
        mut place: Place,
        value: u16,
        span: Span,
    ) -> R<()> {
        if let Place::With { base, key, name } = place {
            return self.with_store(f, (base, key, name), value, span);
        }
        self.prepare_reference(f, &mut place, span)?;
        self.emit(
            f,
            match place {
                Place::Name(name) => I::SetName { name, src: value },
                Place::With { .. } => unreachable!("with places store through with_store"),
                Place::Private { object, name } => I::PrivateSet {
                    object,
                    name,
                    value,
                },
                Place::Property { object, key, .. } => I::SetProperty { object, key, value },
                Place::Super {
                    base,
                    receiver,
                    key,
                    ..
                } => I::SuperSet {
                    base,
                    receiver,
                    key,
                    value,
                },
            },
            span,
        )?;
        Ok(())
    }
    /// Stores through a Reference captured before the right operand ran, or
    /// through the place itself when none was needed.
    fn store_captured(
        &mut self,
        f: &mut FunctionBuilder,
        place: Place,
        captured: Option<u16>,
        value: u16,
        span: Span,
    ) -> R<()> {
        let Some(reference) = captured else {
            return self.store(f, place, value, span);
        };
        self.emit(
            f,
            I::StoreNameReference {
                reference,
                src: value,
            },
            span,
        )?;
        Ok(())
    }
    fn assignment_place(
        &mut self,
        f: &mut FunctionBuilder,
        target: &AssignmentTarget<'_>,
    ) -> R<Place> {
        match target {
            AssignmentTarget::AssignmentTargetIdentifier(v) => {
                self.name_place(f, v.name.as_str(), v.span)
            }
            AssignmentTarget::PrivateFieldExpression(v) => self.private_place(f, v),
            AssignmentTarget::StaticMemberExpression(v) => {
                let (place, _) = self.member_place(f, &v.object, v.optional, false, |c, f| {
                    c.text(f, v.property.name.as_str(), v.span)
                })?;
                Ok(place)
            }
            AssignmentTarget::ComputedMemberExpression(v) => {
                let (place, _) = self.member_place(f, &v.object, v.optional, true, |c, f| {
                    c.expr(f, &v.expression)
                })?;
                Ok(place)
            }
            _ => Err(self.err(target.span(), "unsupported assignment target")),
        }
    }
    fn update_place(
        &mut self,
        f: &mut FunctionBuilder,
        target: &SimpleAssignmentTarget<'_>,
    ) -> R<Place> {
        match target {
            SimpleAssignmentTarget::AssignmentTargetIdentifier(v) => {
                self.name_place(f, v.name.as_str(), v.span)
            }
            SimpleAssignmentTarget::PrivateFieldExpression(v) => self.private_place(f, v),
            SimpleAssignmentTarget::StaticMemberExpression(v) => {
                let (place, _) = self.member_place(f, &v.object, v.optional, false, |c, f| {
                    c.text(f, v.property.name.as_str(), v.span)
                })?;
                Ok(place)
            }
            SimpleAssignmentTarget::ComputedMemberExpression(v) => {
                let (place, _) = self.member_place(f, &v.object, v.optional, true, |c, f| {
                    c.expr(f, &v.expression)
                })?;
                Ok(place)
            }
            _ => Err(self.err(target.span(), "unsupported update target")),
        }
    }
    fn key(&mut self, f: &mut FunctionBuilder, key: &PropertyKey<'_>) -> R<u16> {
        match key {
            PropertyKey::StaticIdentifier(v) => self.text(f, v.name.as_str(), v.span),
            _ => {
                let value = self.expr(
                    f,
                    key.as_expression().ok_or_else(|| {
                        self.err(key.span(), "private properties are unsupported")
                    })?,
                )?;
                // Literal property names are converted before their initializer
                // or method definition, unlike a deferred member Reference.
                self.emit(f, I::ToPropertyKey { dst: value, value }, key.span())?;
                Ok(value)
            }
        }
    }
    fn member_place(
        &mut self,
        f: &mut FunctionBuilder,
        object: &Expression<'_>,
        optional: bool,
        computed: bool,
        key: impl FnOnce(&mut Self, &mut FunctionBuilder) -> R<u16>,
    ) -> R<(Place, u16)> {
        if matches!(object.get_inner_expression(), Expression::Super(_)) {
            let base = self.reg(f, object.span())?;
            let receiver = self.reg(f, object.span())?;
            // GetThisBinding precedes key effects; GetSuperBase follows them.
            self.emit(f, I::This { dst: receiver }, object.span())?;
            let key = key(self, f)?;
            self.emit(f, I::SuperReference { base, receiver }, object.span())?;
            Ok((
                Place::Super {
                    base,
                    receiver,
                    key,
                    prepared: !computed,
                },
                receiver,
            ))
        } else {
            let span = object.span();
            let object = self.expr(f, object)?;
            if optional {
                self.chain_guard(f, object, span)?;
            }
            let key = key(self, f)?;
            Ok((
                Place::Property {
                    object,
                    key,
                    prepared: !computed,
                },
                object,
            ))
        }
    }
    fn named_initializer(
        &mut self,
        f: &mut FunctionBuilder,
        expression: &Expression<'_>,
        name: &str,
    ) -> R<u16> {
        if let Expression::ClassExpression(class) = expression.get_inner_expression() {
            self.class_expression(f, class, Some(name))
        } else {
            let value = self.expr(f, expression)?;
            let anonymous = match expression.get_inner_expression() {
                Expression::FunctionExpression(function) => function.id.is_none(),
                Expression::ArrowFunctionExpression(_) => true,
                _ => false,
            };
            if anonymous {
                let key = self.text(f, name, expression.span())?;
                self.emit(
                    f,
                    I::SetFunctionName {
                        function: value,
                        key,
                        kind: JsClassMethodKind::Method,
                    },
                    expression.span(),
                )?;
            }
            Ok(value)
        }
    }
    /// Evaluates the right operand of `=`, `&&=`, `||=` or `??=`. An anonymous
    /// function or class assigned to an unparenthesized identifier takes its name.
    /// True when the function itself declares `name`, so an identifier
    /// reference to it from the function's own code always resolves.
    fn declares(f: &FunctionBuilder, name: &str) -> bool {
        f.function.params.iter().any(|param| param == name)
            || f.function.locals.iter().any(|local| local == name)
            || f.function
                .lexicals
                .iter()
                .any(|lexical| lexical.name == name)
    }
    /// True when evaluating the expression runs no guest code and writes no
    /// property, so it cannot create a binding. A conservative answer of
    /// false only selects the more careful of two correct lowerings.
    fn creates_no_binding(f: &FunctionBuilder, expression: &Expression<'_>) -> bool {
        match expression.get_inner_expression() {
            Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BigIntLiteral(_)
            | Expression::StringLiteral(_)
            | Expression::RegExpLiteral(_)
            | Expression::ThisExpression(_)
            | Expression::FunctionExpression(_)
            | Expression::ArrowFunctionExpression(_) => true,
            Expression::TemplateLiteral(template) => template.expressions.is_empty(),
            Expression::Identifier(id) => Self::declares(f, id.name.as_str()),
            Expression::UnaryExpression(unary) => {
                matches!(unary.operator.as_str(), "!" | "typeof" | "void")
                    && Self::creates_no_binding(f, &unary.argument)
            }
            _ => false,
        }
    }
    fn assigned_value(
        &mut self,
        f: &mut FunctionBuilder,
        target: &AssignmentTarget<'_>,
        expression: &Expression<'_>,
        assignment: Span,
    ) -> R<u16> {
        match target {
            // The parser keeps no node for a parenthesized target such as
            // `(fn) = function() {}`, which must stay anonymous. Its identifier
            // then starts after the assignment expression does.
            AssignmentTarget::AssignmentTargetIdentifier(id)
                if id.span.start == assignment.start =>
            {
                self.named_initializer(f, expression, id.name.as_str())
            }
            _ => self.expr(f, expression),
        }
    }
    fn class_key(
        &mut self,
        f: &mut FunctionBuilder,
        property: &PropertyKey<'_>,
        computed: bool,
    ) -> R<u16> {
        if !computed {
            return self.key(f, property);
        }
        let expression = property.as_expression().ok_or_else(|| {
            self.err(
                property.span(),
                "private class members are not supported yet",
            )
        })?;
        let value = self.class_strict_expression(f, expression)?;
        self.emit(f, I::ToPropertyKey { dst: value, value }, property.span())?;
        Ok(value)
    }
    fn class_strict_expression(
        &mut self,
        f: &mut FunctionBuilder,
        expression: &Expression<'_>,
    ) -> R<u16> {
        if self.functions.len() >= self.limits.functions {
            return Err(self.err(expression.span(), "JavaScript function limit exceeded"));
        }
        let index = self.functions.len() as u32;
        self.functions
            .push(Self::empty(String::new(), vec![], true));
        self.spans.push(None);
        let mut builder = FunctionBuilder {
            function: Self::empty(String::new(), vec![], true),
            await_allowed: f.await_allowed,
            controls: vec![],
            scopes: 0,
            handlers: 0,
            completion: None,
            annex_blocked: BTreeMap::new(),
            annex_names: BTreeMap::new(),
            annex_declarations: BTreeMap::new(),
            chain_exits: Vec::new(),
            with_scratch: None,
            module_top: f.module_top,
        };
        // Computed names are strict class code but retain the surrounding this,
        // arguments, super and new.target through an internal lexical arrow.
        builder.function.arrow = true;
        let value = self.expr(&mut builder, expression)?;
        self.emit(&mut builder, I::Return { value }, expression.span())?;
        self.functions[index as usize] = builder.function;
        let callee = self.reg(f, expression.span())?;
        self.emit(
            f,
            I::Closure {
                dst: callee,
                function: index,
            },
            expression.span(),
        )?;
        let this = self.constant(f, C::Undefined, expression.span())?;
        let dst = self.reg(f, expression.span())?;
        self.emit(
            f,
            I::Call {
                dst,
                callee,
                this,
                args: vec![],
            },
            expression.span(),
        )?;
        Ok(dst)
    }
    fn arguments(
        &mut self,
        f: &mut FunctionBuilder,
        arguments: &[Argument<'_>],
        span: Span,
    ) -> R<Arguments> {
        if !arguments
            .iter()
            .any(|arg| matches!(arg, Argument::SpreadElement(_)))
        {
            let mut registers = Vec::with_capacity(arguments.len());
            for argument in arguments {
                let expression = argument
                    .as_expression()
                    .ok_or_else(|| self.err(argument.span(), "unsupported argument"))?;
                registers.push(self.expr(f, expression)?);
            }
            return Ok(Arguments::Fixed(registers));
        }

        // The callee and receiver were already captured by the caller. The
        // private list stays rooted in this authored frame, preserving direct
        // eval's environment and each argument's left-to-right evaluation.
        let list = self.reg(f, span)?;
        self.emit(f, I::ArgumentsNew { dst: list }, span)?;
        let cleanup = self.emit(f, I::PushFinally { target: 0 }, span)?;
        f.handlers += 1;
        for argument in arguments {
            let argument_span = argument.span();
            if let Argument::SpreadElement(spread) = argument {
                let iterable = self.expr(f, &spread.argument)?;
                let iterator = self.reg(f, argument_span)?;
                self.emit(
                    f,
                    I::GetIterator {
                        dst: iterator,
                        value: iterable,
                    },
                    argument_span,
                )?;
                let start = f.function.code.len();
                let available = self.reg(f, argument_span)?;
                self.emit(
                    f,
                    I::IteratorStep {
                        dst: available,
                        iterator,
                    },
                    argument_span,
                )?;
                let end = self.emit(
                    f,
                    I::JumpIfFalse {
                        condition: available,
                        target: 0,
                    },
                    argument_span,
                )?;
                let value = self.reg(f, argument_span)?;
                self.emit(
                    f,
                    I::IteratorValue {
                        dst: value,
                        iterator,
                    },
                    argument_span,
                )?;
                self.emit(f, I::ArgumentsAppend { list, value }, argument_span)?;
                self.emit(f, I::Jump { target: start }, argument_span)?;
                Self::patch(f, end, f.function.code.len());
            } else {
                let expression = argument
                    .as_expression()
                    .ok_or_else(|| self.err(argument_span, "unsupported argument"))?;
                let value = self.expr(f, expression)?;
                self.emit(f, I::ArgumentsAppend { list, value }, argument_span)?;
            }
        }
        self.emit(f, I::PopFinally, span)?;
        f.handlers -= 1;
        let normal = self.emit(f, I::Jump { target: 0 }, span)?;
        Self::patch(f, cleanup, f.function.code.len());
        // This trampoline only releases private storage. Argument-list spread
        // never performs IteratorClose, including next/done/value failures.
        // EndFinally restores the original exception and its source location.
        self.emit(f, I::ArgumentsDrop { list }, span)?;
        self.emit(f, I::EndFinally, span)?;
        Self::patch(f, normal, f.function.code.len());
        Ok(Arguments::Dynamic(list))
    }
    fn array_expression(&mut self, f: &mut FunctionBuilder, array: &ArrayExpression<'_>) -> R<u16> {
        let span = array.span;
        if !array
            .elements
            .iter()
            .any(|item| matches!(item, ArrayExpressionElement::SpreadElement(_)))
        {
            // Preserve the compact fixed-literal instruction when no dynamic
            // accumulation is needed. None denotes a hole, not undefined.
            let mut items = vec![];
            for item in &array.elements {
                if matches!(item, ArrayExpressionElement::Elision(_)) {
                    items.push(None);
                } else {
                    let expression = item
                        .as_expression()
                        .ok_or_else(|| self.err(item.span(), "unsupported array element"))?;
                    items.push(Some(self.expr(f, expression)?));
                }
            }
            let dst = self.reg(f, span)?;
            self.emit(f, I::Array { dst, items }, span)?;
            return Ok(dst);
        }

        // The intrinsic target remains unexposed until the literal completes.
        // Own data definitions must bypass inherited setters/read-only indices.
        let dst = self.reg(f, span)?;
        self.emit(f, I::Array { dst, items: vec![] }, span)?;
        let index = self.constant(f, C::Number(0.0), span)?;
        let one = self.constant(f, C::Number(1.0), span)?;
        let length = self.text(f, "length", span)?;
        for item in &array.elements {
            let item_span = item.span();
            match item {
                ArrayExpressionElement::Elision(_) => {
                    self.emit(
                        f,
                        I::Binary {
                            dst: index,
                            op: B::Add,
                            left: index,
                            right: one,
                        },
                        item_span,
                    )?;
                    // ArrayAccumulation explicitly sets length for elisions.
                    // This fresh array's own length is writable; invalid lengths
                    // still throw RangeError in either source strictness mode.
                    self.emit(
                        f,
                        I::SetProperty {
                            object: dst,
                            key: length,
                            value: index,
                        },
                        item_span,
                    )?;
                }
                ArrayExpressionElement::SpreadElement(spread) => {
                    let iterable = self.expr(f, &spread.argument)?;
                    let iterator = self.reg(f, item_span)?;
                    self.emit(
                        f,
                        I::GetIterator {
                            dst: iterator,
                            value: iterable,
                        },
                        item_span,
                    )?;
                    let start = f.function.code.len();
                    let available = self.reg(f, item_span)?;
                    self.emit(
                        f,
                        I::IteratorStep {
                            dst: available,
                            iterator,
                        },
                        item_span,
                    )?;
                    let end = self.emit(
                        f,
                        I::JumpIfFalse {
                            condition: available,
                            target: 0,
                        },
                        item_span,
                    )?;
                    let value = self.reg(f, item_span)?;
                    self.emit(
                        f,
                        I::IteratorValue {
                            dst: value,
                            iterator,
                        },
                        item_span,
                    )?;
                    self.emit(
                        f,
                        I::DefineDataProperty {
                            object: dst,
                            key: index,
                            value,
                        },
                        item_span,
                    )?;
                    self.emit(
                        f,
                        I::Binary {
                            dst: index,
                            op: B::Add,
                            left: index,
                            right: one,
                        },
                        item_span,
                    )?;
                    // Spread never installs the for-of body cleanup: errors in
                    // next/done/value propagate without invoking return.
                    self.emit(f, I::Jump { target: start }, item_span)?;
                    Self::patch(f, end, f.function.code.len());
                }
                _ => {
                    let expression = item
                        .as_expression()
                        .ok_or_else(|| self.err(item_span, "unsupported array element"))?;
                    let value = self.expr(f, expression)?;
                    self.emit(
                        f,
                        I::DefineDataProperty {
                            object: dst,
                            key: index,
                            value,
                        },
                        item_span,
                    )?;
                    self.emit(
                        f,
                        I::Binary {
                            dst: index,
                            op: B::Add,
                            left: index,
                            right: one,
                        },
                        item_span,
                    )?;
                }
            }
        }
        // No final length assignment: own array-index definitions grow length,
        // while ordinary keys beyond array indices do not. Keep index numeric.
        Ok(dst)
    }

    fn expr(&mut self, f: &mut FunctionBuilder, e: &Expression<'_>) -> R<u16> {
        self.depth += 1;
        if self.depth > self.limits.lowering_depth {
            return Err(self.err(e.span(), "JavaScript lowering depth limit exceeded"));
        }
        let result = self.expr_inner(f, e);
        self.depth -= 1;
        result
    }
    fn expr_inner(&mut self, f: &mut FunctionBuilder, e: &Expression<'_>) -> R<u16> {
        let span = e.span();
        match e {
            Expression::AwaitExpression(expression) => {
                if !f.await_allowed {
                    return Err(self.err(span, "await outside an async function is unsupported"));
                }
                if f.module_top {
                    self.top_level_await = true;
                }
                let value = self.expr(f, &expression.argument)?;
                let dst = self.reg(f, span)?;
                self.emit(f, I::Await { dst, value }, span)?;
                Ok(dst)
            }
            Expression::YieldExpression(expression) => {
                let value = if let Some(argument) = &expression.argument {
                    self.expr(f, argument)?
                } else {
                    self.constant(f, C::Undefined, span)?
                };
                let dst = self.reg(f, span)?;
                let instruction = if expression.delegate {
                    I::YieldDelegate { dst, value }
                } else {
                    I::Yield { dst, value }
                };
                self.emit(f, instruction, span)?;
                Ok(dst)
            }
            Expression::BooleanLiteral(v) => self.constant(f, C::Boolean(v.value), span),
            Expression::NullLiteral(_) => self.constant(f, C::Null, span),
            Expression::NumericLiteral(v) => self.constant(f, C::Number(v.value), span),
            Expression::BigIntLiteral(v) => {
                let dst = self.reg(f, span)?;
                self.emit(
                    f,
                    I::BigIntLiteral {
                        dst,
                        value: v.value.as_str().encode_utf16().collect::<Vec<_>>().into(),
                    },
                    span,
                )?;
                Ok(dst)
            }
            Expression::StringLiteral(v) => self.constant(
                f,
                C::String(string_units(v.value.as_str(), v.lone_surrogates).into()),
                span,
            ),
            Expression::TemplateLiteral(template) => {
                let cooked = |quasi: &TemplateElement<'_>| {
                    quasi.value.cooked.as_ref().map(|value| {
                        C::String(string_units(value.as_str(), quasi.lone_surrogates).into())
                    })
                };
                let first = template
                    .quasis
                    .first()
                    .and_then(cooked)
                    .ok_or_else(|| self.err(span, "template has no cooked head"))?;
                let mut result = self.constant(f, first, span)?;
                for (expression, quasi) in template.expressions.iter().zip(&template.quasis[1..]) {
                    let value = self.expr(f, expression)?;
                    let text = self.reg(f, expression.span())?;
                    // ToString occurs before evaluation of the next expression.
                    // The intrinsic instruction also preserves the string hint
                    // across guest getters/calls/yields without consulting String.
                    self.emit(f, I::ToString { dst: text, value }, expression.span())?;
                    let joined = self.reg(f, span)?;
                    self.emit(
                        f,
                        I::Binary {
                            dst: joined,
                            op: B::Add,
                            left: result,
                            right: text,
                        },
                        span,
                    )?;
                    let tail = cooked(quasi)
                        .ok_or_else(|| self.err(quasi.span, "template has no cooked tail"))?;
                    let tail = self.constant(f, tail, quasi.span)?;
                    result = self.reg(f, span)?;
                    self.emit(
                        f,
                        I::Binary {
                            dst: result,
                            op: B::Add,
                            left: joined,
                            right: tail,
                        },
                        span,
                    )?;
                }
                Ok(result)
            }
            Expression::TaggedTemplateExpression(v) => {
                // The tag is evaluated as a call target first, keeping a member
                // tag's receiver; the site object precedes the substitutions.
                let (callee, this) = self.callee(f, &v.tag)?;
                let mut cooked = Vec::with_capacity(v.quasi.quasis.len());
                let mut raw = Vec::with_capacity(v.quasi.quasis.len());
                for quasi in &v.quasi.quasis {
                    cooked.push(
                        quasi.value.cooked.as_ref().map(|value| {
                            string_units(value.as_str(), quasi.lone_surrogates).into()
                        }),
                    );
                    // Template raw values normalize CRLF and CR to LF.
                    let text = quasi.value.raw.as_str().replace("\r\n", "\n");
                    let text = text.replace('\r', "\n");
                    raw.push(crate::dynamic_source::units(&text).into());
                }
                let site = self.template_sites;
                self.template_sites = site
                    .checked_add(1)
                    .ok_or_else(|| self.err(span, "JavaScript template site limit exceeded"))?;
                let template = self.reg(f, span)?;
                self.emit(
                    f,
                    I::TemplateObject {
                        dst: template,
                        site,
                        cooked,
                        raw,
                    },
                    v.quasi.span,
                )?;
                let mut args = vec![template];
                for expression in &v.quasi.expressions {
                    args.push(self.expr(f, expression)?);
                }
                let dst = self.reg(f, span)?;
                self.emit(
                    f,
                    I::Call {
                        dst,
                        callee,
                        this,
                        args,
                    },
                    span,
                )?;
                Ok(dst)
            }
            Expression::Identifier(v) => {
                let mut place = self.name_place(f, v.name.as_str(), span)?;
                self.load(f, &mut place, span)
            }
            Expression::ThisExpression(_) => {
                let dst = self.reg(f, span)?;
                self.emit(f, I::This { dst }, span)?;
                Ok(dst)
            }
            Expression::ImportMeta(_) => {
                if self.module.is_none() {
                    return Err(self.err(span, "import.meta outside a module"));
                }
                let dst = self.reg(f, span)?;
                self.emit(f, I::ImportMeta { dst }, span)?;
                Ok(dst)
            }
            Expression::ImportExpression(import) => {
                if import.phase.is_some() {
                    return Err(self.err(span, "import phases are not supported yet"));
                }
                let specifier = self.expr(f, &import.source)?;
                let options = match &import.options {
                    Some(options) => self.expr(f, options)?,
                    None => self.constant(f, C::Undefined, span)?,
                };
                let dst = self.reg(f, span)?;
                self.emit(
                    f,
                    I::ImportCall {
                        dst,
                        specifier,
                        options,
                    },
                    span,
                )?;
                Ok(dst)
            }
            Expression::NewTarget(_) => {
                let dst = self.reg(f, span)?;
                self.emit(f, I::NewTarget { dst }, span)?;
                Ok(dst)
            }
            Expression::ClassExpression(class) => self.class_expression(f, class, None),
            Expression::ParenthesizedExpression(v) => self.expr(f, &v.expression),
            Expression::SequenceExpression(v) => {
                let mut result = None;
                for e in &v.expressions {
                    result = Some(self.expr(f, e)?);
                }
                result.ok_or_else(|| self.err(span, "empty sequence expression"))
            }
            Expression::ArrayExpression(v) => self.array_expression(f, v),
            Expression::ObjectExpression(v) => {
                let dst = self.reg(f, span)?;
                self.emit(f, I::Object { dst }, span)?;
                for prop in &v.properties {
                    let p = match prop {
                        ObjectPropertyKind::ObjectProperty(p) => p,
                        ObjectPropertyKind::SpreadProperty(spread) => {
                            let source = self.expr(f, &spread.argument)?;
                            self.emit(
                                f,
                                I::CopyDataProperties {
                                    target: dst,
                                    source,
                                },
                                spread.span,
                            )?;
                            continue;
                        }
                    };
                    if p.kind == PropertyKind::Init
                        && !p.computed
                        && !p.shorthand
                        && !p.method
                        && p.key.is_specific_static_name("__proto__")
                    {
                        // Sets the prototype without defining a property, and
                        // without naming an anonymous function value.
                        let value = self.expr(f, &p.value)?;
                        self.emit(f, I::LiteralPrototype { object: dst, value }, p.span)?;
                        continue;
                    }
                    let key = self.key(f, &p.key)?;
                    let value = if let Expression::ClassExpression(class) =
                        p.value.get_inner_expression()
                        && class.id.is_none()
                    {
                        self.class_expression_key(f, class, Some(key))?
                    } else {
                        if p.method || p.kind != PropertyKind::Init {
                            self.source_override = Some(p.span);
                        }
                        self.expr(f, &p.value)?
                    };
                    if p.method || p.kind != PropertyKind::Init {
                        // Concise methods and accessors retain their defining
                        // object for super, including parameter initializers.
                        // Ordinary function-valued properties stay constructors.
                        self.emit(
                            f,
                            I::MakeMethod {
                                function: value,
                                home: dst,
                            },
                            p.span,
                        )?;
                    }
                    let anonymous = match p.value.get_inner_expression() {
                        Expression::FunctionExpression(function) => function.id.is_none(),
                        Expression::ArrowFunctionExpression(_) => true,
                        // Anonymous classes were named before static initialization.
                        // Repeating SetFunctionName here could overwrite a static name.
                        Expression::ClassExpression(_) => false,
                        _ => false,
                    };
                    if p.method || p.kind != PropertyKind::Init || anonymous {
                        let kind = match p.kind {
                            PropertyKind::Init => JsClassMethodKind::Method,
                            PropertyKind::Get => JsClassMethodKind::Getter,
                            PropertyKind::Set => JsClassMethodKind::Setter,
                        };
                        self.emit(
                            f,
                            I::SetFunctionName {
                                function: value,
                                key,
                                kind,
                            },
                            p.span,
                        )?;
                    }
                    match p.kind {
                        PropertyKind::Init => {
                            self.emit(
                                f,
                                I::DefineDataProperty {
                                    object: dst,
                                    key,
                                    value,
                                },
                                p.span,
                            )?;
                        }
                        PropertyKind::Get => {
                            self.emit(
                                f,
                                I::DefineAccessor {
                                    object: dst,
                                    key,
                                    getter: Some(value),
                                    setter: None,
                                },
                                p.span,
                            )?;
                        }
                        PropertyKind::Set => {
                            self.emit(
                                f,
                                I::DefineAccessor {
                                    object: dst,
                                    key,
                                    getter: None,
                                    setter: Some(value),
                                },
                                p.span,
                            )?;
                        }
                    }
                }
                Ok(dst)
            }
            Expression::ArrowFunctionExpression(arrow) => {
                let function = self.arrow(f, arrow)?;
                let dst = self.reg(f, span)?;
                self.emit(f, I::Closure { dst, function }, span)?;
                Ok(dst)
            }
            Expression::FunctionExpression(fun) => {
                let function = self.function(f, fun)?;
                let dst = self.reg(f, span)?;
                if let Some(id) = &fun.id {
                    self.emit(
                        f,
                        I::NamedClosure {
                            dst,
                            function,
                            name: id.name.to_string(),
                        },
                        span,
                    )?;
                } else {
                    self.emit(f, I::Closure { dst, function }, span)?;
                }
                Ok(dst)
            }
            Expression::PrivateFieldExpression(v) => self.private_member(f, v, span),
            Expression::ChainExpression(v) => {
                f.chain_exits.push(Vec::new());
                let value = match &v.expression {
                    ChainElement::CallExpression(call) => self.call_expression(f, call, span),
                    ChainElement::StaticMemberExpression(m) => self.static_member(f, m, span),
                    ChainElement::ComputedMemberExpression(m) => self.computed_member(f, m, span),
                    ChainElement::PrivateFieldExpression(m) => self.private_member(f, m, span),
                    ChainElement::TSNonNullExpression(_) => {
                        Err(self.err(span, "unsupported JavaScript expression"))
                    }
                };
                let exits = f.chain_exits.pop().unwrap_or_default();
                self.chain_finish(f, value?, exits, C::Undefined, span)
            }
            Expression::PrivateInExpression(v) => {
                let object = self.expr(f, &v.right)?;
                let dst = self.reg(f, span)?;
                self.emit(
                    f,
                    I::PrivateIn {
                        dst,
                        object,
                        name: v.left.name.to_string(),
                    },
                    span,
                )?;
                Ok(dst)
            }
            Expression::StaticMemberExpression(v) => self.static_member(f, v, span),
            Expression::ComputedMemberExpression(v) => self.computed_member(f, v, span),
            Expression::CallExpression(v) => self.call_expression(f, v, span),
            Expression::NewExpression(v) => {
                let callee = self.expr(f, &v.callee)?;
                let arguments = self.arguments(f, &v.arguments, span)?;
                let dst = self.reg(f, span)?;
                let instruction = match arguments {
                    Arguments::Fixed(args) => I::Construct { dst, callee, args },
                    Arguments::Dynamic(list) => I::ConstructArguments { dst, callee, list },
                };
                self.emit(f, instruction, span)?;
                Ok(dst)
            }
            Expression::RegExpLiteral(v) => {
                let source = crate::dynamic_source::units(v.regex.pattern.text.as_str());
                let flags = v.regex.flags.to_string().encode_utf16().collect::<Vec<_>>();
                rustscript_vm::js::validate_regex_literal(&source, &flags).map_err(|error| {
                    let mut diagnostic = self.err(span, error.message);
                    diagnostic.kind = if error.resource {
                        crate::DiagnosticKind::Resource
                    } else if error.unsupported {
                        crate::DiagnosticKind::Unsupported
                    } else {
                        crate::DiagnosticKind::Syntax
                    };
                    diagnostic
                })?;
                let dst = self.reg(f, span)?;
                self.emit(f, I::RegExp { dst, source, flags }, span)?;
                Ok(dst)
            }
            Expression::UnaryExpression(v) => {
                if v.operator.as_str() == "typeof"
                    && let Expression::Identifier(id) = v.argument.get_inner_expression()
                {
                    if let Place::With { base, key, name } =
                        self.name_place(f, id.name.as_str(), span)?
                    {
                        return self.with_load(f, (base, key, name.as_str()), true, span);
                    }
                    let dst = self.reg(f, span)?;
                    self.emit(
                        f,
                        I::TypeOfName {
                            dst,
                            name: id.name.to_string(),
                        },
                        span,
                    )?;
                    return Ok(dst);
                }
                if v.operator.as_str() == "delete" {
                    return self.delete(f, v.argument.get_inner_expression(), span);
                }
                let op = match v.operator.as_str() {
                    "!" => U::Not,
                    "-" => U::Negate,
                    "+" => U::Plus,
                    "~" => U::BitNot,
                    "typeof" => U::TypeOf,
                    "void" => U::Void,
                    _ => return Err(self.err(span, "unsupported unary operator")),
                };
                let value = self.expr(f, &v.argument)?;
                let dst = self.reg(f, span)?;
                self.emit(f, I::Unary { dst, op, value }, span)?;
                Ok(dst)
            }
            Expression::BinaryExpression(v) => {
                let op = self.binary(v.operator.as_str(), span)?;
                let left = self.expr(f, &v.left)?;
                let right = self.expr(f, &v.right)?;
                let dst = self.reg(f, span)?;
                self.emit(
                    f,
                    I::Binary {
                        dst,
                        op,
                        left,
                        right,
                    },
                    span,
                )?;
                Ok(dst)
            }
            Expression::LogicalExpression(v) => {
                let left = self.expr(f, &v.left)?;
                let dst = self.reg(f, span)?;
                self.emit(f, I::Move { dst, src: left }, span)?;
                if v.operator.as_str() == "??" {
                    // Only undefined and null select the right operand. Strict
                    // comparison keeps IsHTMLDDA objects non-nullish.
                    let end = self.nullish_skip(f, left, span)?;
                    let right = self.expr(f, &v.right)?;
                    self.emit(f, I::Move { dst, src: right }, span)?;
                    Self::patch(f, end, f.function.code.len());
                    return Ok(dst);
                }
                let branch = self.emit(
                    f,
                    I::JumpIfFalse {
                        condition: left,
                        target: 0,
                    },
                    span,
                )?;
                match v.operator.as_str() {
                    "&&" => {
                        let right = self.expr(f, &v.right)?;
                        self.emit(f, I::Move { dst, src: right }, span)?;
                        Self::patch(f, branch, f.function.code.len());
                    }
                    "||" => {
                        let end = self.emit(f, I::Jump { target: 0 }, span)?;
                        Self::patch(f, branch, f.function.code.len());
                        let right = self.expr(f, &v.right)?;
                        self.emit(f, I::Move { dst, src: right }, span)?;
                        Self::patch(f, end, f.function.code.len());
                    }
                    _ => return Err(self.err(span, "unsupported logical operator")),
                }
                Ok(dst)
            }
            Expression::ConditionalExpression(v) => {
                let condition = self.expr(f, &v.test)?;
                let dst = self.reg(f, span)?;
                let no = self.emit(
                    f,
                    I::JumpIfFalse {
                        condition,
                        target: 0,
                    },
                    span,
                )?;
                let yes = self.expr(f, &v.consequent)?;
                self.emit(f, I::Move { dst, src: yes }, span)?;
                let end = self.emit(f, I::Jump { target: 0 }, span)?;
                Self::patch(f, no, f.function.code.len());
                let alt = self.expr(f, &v.alternate)?;
                self.emit(f, I::Move { dst, src: alt }, span)?;
                Self::patch(f, end, f.function.code.len());
                Ok(dst)
            }
            Expression::AssignmentExpression(v) => {
                if matches!(
                    v.left,
                    AssignmentTarget::ArrayAssignmentTarget(_)
                        | AssignmentTarget::ObjectAssignmentTarget(_)
                ) {
                    let value = self.expr(f, &v.right)?;
                    self.assignment_pattern(f, &v.left, value)?;
                    return Ok(value);
                }
                let mut place = self.assignment_place(f, &v.left)?;
                // A sloppy direct eval in the right operand may declare a
                // nearer variable of the same name. The Reference chosen
                // before it runs must still receive the value.
                let captured = if let Place::Name(name) = &place
                    && !f.function.strict
                    && with_scope::calls_direct_eval(&v.right)
                {
                    let dst = self.reg(f, span)?;
                    self.emit(
                        f,
                        I::ResolveNameReference {
                            dst,
                            name: name.clone(),
                        },
                        span,
                    )?;
                    Some(dst)
                } else {
                    None
                };
                if matches!(v.operator.as_str(), "&&=" | "||=" | "??=") {
                    // Logical assignment evaluates and stores the right operand only
                    // when the current value does not short-circuit.
                    let left = self.load(f, &mut place, span)?;
                    let dst = self.reg(f, span)?;
                    self.emit(f, I::Move { dst, src: left }, span)?;
                    let end = match v.operator.as_str() {
                        "&&=" => self.emit(
                            f,
                            I::JumpIfFalse {
                                condition: left,
                                target: 0,
                            },
                            span,
                        )?,
                        "||=" => {
                            let assign = self.emit(
                                f,
                                I::JumpIfFalse {
                                    condition: left,
                                    target: 0,
                                },
                                span,
                            )?;
                            let end = self.emit(f, I::Jump { target: 0 }, span)?;
                            Self::patch(f, assign, f.function.code.len());
                            end
                        }
                        _ => self.nullish_skip(f, left, span)?,
                    };
                    let right = self.assigned_value(f, &v.left, &v.right, v.span)?;
                    self.emit(f, I::Move { dst, src: right }, span)?;
                    self.store_captured(f, place, captured, right, span)?;
                    Self::patch(f, end, f.function.code.len());
                    return Ok(dst);
                }
                let left = if v.operator.as_str() != "=" {
                    Some(self.load(f, &mut place, span)?)
                } else {
                    None
                };
                // PutValue throws for a strict Reference that was
                // unresolvable when the assignment began, even when the right
                // operand has created the binding since.
                let unresolvable = if let Place::Name(name) = &place
                    && left.is_none()
                    && captured.is_none()
                    && f.function.strict
                    && !Self::declares(f, name)
                    && !Self::creates_no_binding(f, &v.right)
                {
                    let dst = self.reg(f, span)?;
                    self.emit(
                        f,
                        I::ProbeUnresolvableName {
                            dst,
                            name: name.clone(),
                        },
                        span,
                    )?;
                    Some((dst, name.clone()))
                } else {
                    None
                };
                let right = if left.is_none() {
                    self.assigned_value(f, &v.left, &v.right, v.span)?
                } else {
                    self.expr(f, &v.right)?
                };
                if let Some((condition, name)) = unresolvable {
                    let resolved = self.emit(
                        f,
                        I::JumpIfFalse {
                            condition,
                            target: 0,
                        },
                        span,
                    )?;
                    self.emit(
                        f,
                        I::ThrowReferenceError {
                            message: format!("{name} is not defined"),
                        },
                        span,
                    )?;
                    Self::patch(f, resolved, f.function.code.len());
                }
                let value = if let Some(left) = left {
                    let op = self.binary(v.operator.as_str().trim_end_matches('='), span)?;
                    let dst = self.reg(f, span)?;
                    self.emit(
                        f,
                        I::Binary {
                            dst,
                            op,
                            left,
                            right,
                        },
                        span,
                    )?;
                    dst
                } else {
                    right
                };
                self.store_captured(f, place, captured, value, span)?;
                Ok(value)
            }
            Expression::UpdateExpression(v) => {
                let mut place = self.update_place(f, &v.argument)?;
                let value = self.load(f, &mut place, span)?;
                let numeric = self.reg(f, span)?;
                self.emit(
                    f,
                    I::Unary {
                        dst: numeric,
                        op: U::ToNumeric,
                        value,
                    },
                    span,
                )?;
                let dst = self.reg(f, span)?;
                let op = if v.operator.as_str() == "++" {
                    U::Increment
                } else {
                    U::Decrement
                };
                self.emit(
                    f,
                    I::Unary {
                        dst,
                        op,
                        value: numeric,
                    },
                    span,
                )?;
                self.store(f, place, dst, span)?;
                Ok(if v.prefix { dst } else { numeric })
            }
            _ => Err(self.err(span, "unsupported JavaScript expression")),
        }
    }
    fn delete(&mut self, f: &mut FunctionBuilder, argument: &Expression<'_>, span: Span) -> R<u16> {
        match argument {
            Expression::StaticMemberExpression(m) => self.delete_static(f, m, span),
            Expression::ComputedMemberExpression(m) => self.delete_computed(f, m, span),
            Expression::ChainExpression(chain) => {
                // A short-circuited chain deletes nothing and yields true.
                f.chain_exits.push(Vec::new());
                let value = match &chain.expression {
                    ChainElement::StaticMemberExpression(m) => self.delete_static(f, m, span),
                    ChainElement::ComputedMemberExpression(m) => self.delete_computed(f, m, span),
                    ChainElement::CallExpression(call) => self
                        .call_expression(f, call, span)
                        .and_then(|_| self.constant(f, C::Boolean(true), span)),
                    _ => Err(self.err(span, "unsupported JavaScript expression")),
                };
                let exits = f.chain_exits.pop().unwrap_or_default();
                self.chain_finish(f, value?, exits, C::Boolean(true), span)
            }
            Expression::Identifier(id) if self.with_depth > 0 => {
                self.with_delete(f, id.name.as_str(), span)
            }
            Expression::Identifier(id) => {
                let dst = self.reg(f, span)?;
                self.emit(
                    f,
                    I::DeleteName {
                        dst,
                        name: id.name.to_string(),
                    },
                    span,
                )?;
                Ok(dst)
            }
            e => {
                self.expr(f, e)?;
                self.constant(f, C::Boolean(true), span)
            }
        }
    }
    fn delete_static(
        &mut self,
        f: &mut FunctionBuilder,
        m: &StaticMemberExpression<'_>,
        span: Span,
    ) -> R<u16> {
        let (place, _) = self.member_place(f, &m.object, m.optional, false, |c, f| {
            c.text(f, m.property.name.as_str(), span)
        })?;
        self.delete_place(f, place, span)
    }
    fn delete_computed(
        &mut self,
        f: &mut FunctionBuilder,
        m: &ComputedMemberExpression<'_>,
        span: Span,
    ) -> R<u16> {
        let (place, _) = self.member_place(f, &m.object, m.optional, true, |c, f| {
            c.expr(f, &m.expression)
        })?;
        self.delete_place(f, place, span)
    }
    fn delete_place(&mut self, f: &mut FunctionBuilder, mut place: Place, span: Span) -> R<u16> {
        if matches!(place, Place::Super { .. }) {
            // ES2025 delete rejects a super reference after key
            // expression evaluation, before ToObject/ToPropertyKey.
            self.emit(
                f,
                I::ThrowReferenceError {
                    message: "cannot delete a super property".into(),
                },
                span,
            )?;
            return self.constant(f, C::Undefined, span);
        }
        self.prepare_reference(f, &mut place, span)?;
        let Place::Property { object, key, .. } = place else {
            unreachable!()
        };
        let dst = self.reg(f, span)?;
        self.emit(f, I::DeleteProperty { dst, object, key }, span)?;
        Ok(dst)
    }
    fn static_member(
        &mut self,
        f: &mut FunctionBuilder,
        v: &StaticMemberExpression<'_>,
        span: Span,
    ) -> R<u16> {
        let (mut place, _) = self.member_place(f, &v.object, v.optional, false, |c, f| {
            c.text(f, v.property.name.as_str(), span)
        })?;
        self.load(f, &mut place, span)
    }
    fn computed_member(
        &mut self,
        f: &mut FunctionBuilder,
        v: &ComputedMemberExpression<'_>,
        span: Span,
    ) -> R<u16> {
        let (mut place, _) = self.member_place(f, &v.object, v.optional, true, |c, f| {
            c.expr(f, &v.expression)
        })?;
        self.load(f, &mut place, span)
    }
    fn private_member(
        &mut self,
        f: &mut FunctionBuilder,
        v: &PrivateFieldExpression<'_>,
        span: Span,
    ) -> R<u16> {
        let mut place = self.private_place(f, v)?;
        self.load(f, &mut place, span)
    }
    fn call_expression(
        &mut self,
        f: &mut FunctionBuilder,
        v: &CallExpression<'_>,
        span: Span,
    ) -> R<u16> {
        let is_super = matches!(v.callee.get_inner_expression(), Expression::Super(_));
        let (callee, this) = if is_super {
            let callee = self.reg(f, span)?;
            self.emit(f, I::SuperConstructor { dst: callee }, span)?;
            let this = self.constant(f, C::Undefined, span)?;
            (callee, this)
        } else {
            self.callee(f, &v.callee)?
        };
        if v.optional {
            self.chain_guard(f, callee, span)?;
        }
        let arguments = self.arguments(f, &v.arguments, span)?;
        let dst = self.reg(f, span)?;
        // `eval?.(source)` is an indirect eval.
        let direct_eval = !v.optional
            && matches!(v.callee.get_inner_expression(), Expression::Identifier(id) if id.name.as_str() == "eval");
        let instruction = match arguments {
            Arguments::Fixed(args) if is_super => I::SuperCall { dst, callee, args },
            Arguments::Fixed(args) if direct_eval => I::DirectEval { dst, callee, args },
            Arguments::Fixed(args) => I::Call {
                dst,
                callee,
                this,
                args,
            },
            Arguments::Dynamic(list) if is_super => I::SuperCallArguments { dst, callee, list },
            Arguments::Dynamic(list) if direct_eval => I::DirectEvalArguments { dst, callee, list },
            Arguments::Dynamic(list) => I::CallArguments {
                dst,
                callee,
                this,
                list,
            },
        };
        self.emit(f, instruction, span)?;
        Ok(dst)
    }
    /// Leaves the innermost optional chain when `value` is undefined or null.
    pub(super) fn chain_guard(&mut self, f: &mut FunctionBuilder, value: u16, span: Span) -> R<()> {
        let proceed = self.nullish_skip(f, value, span)?;
        let exit = self.emit(f, I::Jump { target: 0 }, span)?;
        let Some(exits) = f.chain_exits.last_mut() else {
            return Err(self.err(span, "optional link outside an optional chain"));
        };
        exits.push(exit);
        Self::patch(f, proceed, f.function.code.len());
        Ok(())
    }
    /// Joins a completed optional chain with its short-circuit result.
    fn chain_finish(
        &mut self,
        f: &mut FunctionBuilder,
        value: u16,
        exits: Vec<usize>,
        short_circuit: C,
        span: Span,
    ) -> R<u16> {
        let dst = self.reg(f, span)?;
        self.emit(f, I::Move { dst, src: value }, span)?;
        if exits.is_empty() {
            return Ok(dst);
        }
        let end = self.emit(f, I::Jump { target: 0 }, span)?;
        for exit in exits {
            Self::patch(f, exit, f.function.code.len());
        }
        let fallback = self.constant(f, short_circuit, span)?;
        self.emit(f, I::Move { dst, src: fallback }, span)?;
        Self::patch(f, end, f.function.code.len());
        Ok(dst)
    }
    fn callee(&mut self, f: &mut FunctionBuilder, e: &Expression<'_>) -> R<(u16, u16)> {
        let span = e.span();
        match e.get_inner_expression() {
            Expression::PrivateFieldExpression(v) => self.private_callee(f, v, span),
            Expression::StaticMemberExpression(v) => self.static_callee(f, v, span),
            Expression::ComputedMemberExpression(v) => self.computed_callee(f, v, span),
            Expression::ChainExpression(chain) => {
                // `(a?.b)()` ends the chain but still calls with `a` as receiver.
                f.chain_exits.push(Vec::new());
                let reference = match &chain.expression {
                    ChainElement::PrivateFieldExpression(v) => self.private_callee(f, v, span),
                    ChainElement::StaticMemberExpression(v) => self.static_callee(f, v, span),
                    ChainElement::ComputedMemberExpression(v) => self.computed_callee(f, v, span),
                    ChainElement::CallExpression(v) => self
                        .call_expression(f, v, span)
                        .and_then(|callee| Ok((callee, self.constant(f, C::Undefined, span)?))),
                    ChainElement::TSNonNullExpression(_) => {
                        Err(self.err(span, "unsupported JavaScript expression"))
                    }
                };
                let exits = f.chain_exits.pop().unwrap_or_default();
                let (value, this) = reference?;
                let callee = self.reg(f, span)?;
                let receiver = self.reg(f, span)?;
                self.emit(
                    f,
                    I::Move {
                        dst: callee,
                        src: value,
                    },
                    span,
                )?;
                self.emit(
                    f,
                    I::Move {
                        dst: receiver,
                        src: this,
                    },
                    span,
                )?;
                if !exits.is_empty() {
                    let end = self.emit(f, I::Jump { target: 0 }, span)?;
                    for exit in exits {
                        Self::patch(f, exit, f.function.code.len());
                    }
                    let undefined = self.constant(f, C::Undefined, span)?;
                    for dst in [callee, receiver] {
                        self.emit(
                            f,
                            I::Move {
                                dst,
                                src: undefined,
                            },
                            span,
                        )?;
                    }
                    Self::patch(f, end, f.function.code.len());
                }
                Ok((callee, receiver))
            }
            Expression::Identifier(id) if self.with_depth > 0 => {
                // A function found on a binding object is called with that
                // object as its receiver (WithBaseObject).
                let mut place = self.name_place(f, id.name.as_str(), span)?;
                let callee = self.load(f, &mut place, span)?;
                let Place::With { base, .. } = place else {
                    unreachable!("identifier inside a with statement")
                };
                Ok((callee, base))
            }
            _ => {
                let callee = self.expr(f, e)?;
                let this = self.constant(f, C::Undefined, span)?;
                Ok((callee, this))
            }
        }
    }
    fn private_callee(
        &mut self,
        f: &mut FunctionBuilder,
        v: &PrivateFieldExpression<'_>,
        span: Span,
    ) -> R<(u16, u16)> {
        let mut place = self.private_place(f, v)?;
        let Place::Private { object, .. } = &place else {
            unreachable!()
        };
        let receiver = *object;
        let callee = self.load(f, &mut place, span)?;
        Ok((callee, receiver))
    }
    fn static_callee(
        &mut self,
        f: &mut FunctionBuilder,
        v: &StaticMemberExpression<'_>,
        span: Span,
    ) -> R<(u16, u16)> {
        let (mut place, receiver) =
            self.member_place(f, &v.object, v.optional, false, |c, f| {
                c.text(f, v.property.name.as_str(), span)
            })?;
        let callee = self.load(f, &mut place, span)?;
        Ok((callee, receiver))
    }
    fn computed_callee(
        &mut self,
        f: &mut FunctionBuilder,
        v: &ComputedMemberExpression<'_>,
        span: Span,
    ) -> R<(u16, u16)> {
        let (mut place, receiver) = self.member_place(f, &v.object, v.optional, true, |c, f| {
            c.expr(f, &v.expression)
        })?;
        let callee = self.load(f, &mut place, span)?;
        Ok((callee, receiver))
    }
    /// Emits the nullish test for `value` and falls through when it is
    /// undefined or null. Returns the jump taken for every other value.
    fn nullish_skip(&mut self, f: &mut FunctionBuilder, value: u16, span: Span) -> R<usize> {
        let mut nullish = Vec::new();
        for constant in [C::Undefined, C::Null] {
            let right = self.constant(f, constant, span)?;
            let condition = self.reg(f, span)?;
            self.emit(
                f,
                I::Binary {
                    dst: condition,
                    op: B::StrictNotEqual,
                    left: value,
                    right,
                },
                span,
            )?;
            nullish.push(self.emit(
                f,
                I::JumpIfFalse {
                    condition,
                    target: 0,
                },
                span,
            )?);
        }
        let end = self.emit(f, I::Jump { target: 0 }, span)?;
        for jump in nullish {
            Self::patch(f, jump, f.function.code.len());
        }
        Ok(end)
    }
    fn binary(&self, op: &str, span: Span) -> R<B> {
        Ok(match op {
            "+" => B::Add,
            "-" => B::Subtract,
            "*" => B::Multiply,
            "/" => B::Divide,
            "%" => B::Remainder,
            "**" => B::Exponent,
            "==" => B::Equal,
            "!=" => B::NotEqual,
            "===" => B::StrictEqual,
            "!==" => B::StrictNotEqual,
            "<" => B::Less,
            "<=" => B::LessEqual,
            ">" => B::Greater,
            ">=" => B::GreaterEqual,
            "&" => B::BitAnd,
            "|" => B::BitOr,
            "^" => B::BitXor,
            "<<" => B::LeftShift,
            ">>" => B::RightShift,
            ">>>" => B::UnsignedRightShift,
            "in" => B::In,
            "instanceof" => B::InstanceOf,
            _ => return Err(self.err(span, format!("unsupported binary operator {op}"))),
        })
    }
}
