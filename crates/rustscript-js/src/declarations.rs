//! Block declaration instantiation and the non-strict Annex B var bridge.
//! The lexical closure is created at block entry; its outer var is updated only
//! when evaluation reaches the declaration, including after intervening writes.
use super::*;

impl Compiler<'_> {
    pub(super) fn block_function<'a, 'b>(statement: &'b Statement<'a>) -> Option<&'b Function<'a>> {
        match statement {
            Statement::FunctionDeclaration(function) => Some(function),
            Statement::LabeledStatement(label) => Self::block_function(&label.body),
            _ => None,
        }
    }
    pub(super) fn function_name(&self, function: &Function<'_>) -> R<String> {
        function
            .id
            .as_ref()
            .map(|id| id.name.to_string())
            .ok_or_else(|| self.err(function.span, "function declaration needs a name"))
    }
    pub(super) fn block_bindings(&self, body: &[Statement<'_>]) -> R<Vec<JsLexicalBinding>> {
        let mut bindings = self.lexicals(body)?;
        let mut seen = BTreeSet::new();
        for statement in body {
            if let Some(function) = Self::block_function(statement) {
                let name = self.function_name(function)?;
                if seen.insert(name.clone()) {
                    bindings.push(JsLexicalBinding {
                        name,
                        mutable: true,
                    });
                }
            }
        }
        Ok(bindings)
    }
    pub(super) fn block_initializers(
        &mut self,
        f: &mut FunctionBuilder,
        body: &[Statement<'_>],
        initialized: &mut BTreeSet<String>,
    ) -> R<()> {
        for statement in body {
            if let Some(function) = Self::block_function(statement) {
                self.block_function_initializer(f, function, initialized)?;
            }
        }
        Ok(())
    }
    pub(super) fn block_function_initializer(
        &mut self,
        f: &mut FunctionBuilder,
        function: &Function<'_>,
        initialized: &mut BTreeSet<String>,
    ) -> R<()> {
        let name = self.function_name(function)?;
        let index = self.function(f, function)?;
        let dst = self.reg(f, function.span)?;
        self.emit(
            f,
            I::Closure {
                dst,
                function: index,
            },
            function.span,
        )?;
        // Duplicate ordinary function declarations are permitted only in
        // non-strict blocks (the semantic validator rejects other collisions).
        let instruction = if initialized.insert(name.clone()) {
            I::InitializeName { name, src: dst }
        } else {
            I::SetName { name, src: dst }
        };
        self.emit(f, instruction, function.span)?;
        Ok(())
    }
    pub(super) fn annex_declaration(
        &mut self,
        f: &mut FunctionBuilder,
        function: &Function<'_>,
    ) -> R<()> {
        let name = self.function_name(function)?;
        // Annex B.3.2 only bridges ordinary FunctionDeclarations. Block-scoped
        // generator declarations remain lexical in sloppy code as well.
        if function.generator
            || function.r#async
            || f.function.strict
            || f.annex_blocked.contains_key(&name)
            // A function's own `arguments` binding is never replaced. An
            // arrow function has none, so the bridge creates its own binding.
            || name == "arguments" && f.function.name != "<script>" && !f.function.arrow
        {
            return Ok(());
        }
        let enabled = if let Some(register) = f.annex_names.get(&name) {
            *register
        } else {
            let dst = self.reg(f, function.span)?;
            // This optional binding is deliberately absent from `locals`:
            // an existing global/eval lexical binding suppresses the bridge,
            // rather than making an otherwise valid script an early error.
            self.emit(
                f,
                I::DeclareAnnexB {
                    dst,
                    name: name.clone(),
                },
                function.span,
            )?;
            f.annex_names.insert(name, dst);
            dst
        };
        f.annex_declarations.insert(function.span.start, enabled);
        Ok(())
    }
    pub(super) fn evaluate_function_declaration(
        &mut self,
        f: &mut FunctionBuilder,
        function: &Function<'_>,
    ) -> R<()> {
        if let Some(enabled) = f.annex_declarations.get(&function.span.start).copied() {
            let name = self.function_name(function)?;
            let src = self.reg(f, function.span)?;
            self.emit(
                f,
                I::GetName {
                    dst: src,
                    name: name.clone(),
                },
                function.span,
            )?;
            self.emit(f, I::SetAnnexB { name, src, enabled }, function.span)?;
        }
        Ok(())
    }
    pub(super) fn statement_clause(
        &mut self,
        f: &mut FunctionBuilder,
        statement: &Statement<'_>,
    ) -> R<()> {
        if let Statement::FunctionDeclaration(function) = statement {
            // Annex B.3.3: a bare if/else function is a synthetic singleton
            // block, not an eagerly initialized function-scoped declaration.
            let name = self.function_name(function)?;
            let entered = self.enter_lexicals(
                f,
                vec![JsLexicalBinding {
                    name,
                    mutable: true,
                }],
                function.span,
            )?;
            self.block_function_initializer(f, function, &mut BTreeSet::new())?;
            self.evaluate_function_declaration(f, function)?;
            self.leave_lexicals(f, entered, function.span)
        } else {
            self.statement(f, statement, &[])
        }
    }
    pub(super) fn push_annex_blocked(f: &mut FunctionBuilder, names: &[String]) {
        for name in names {
            *f.annex_blocked.entry(name.clone()).or_default() += 1;
        }
    }
    pub(super) fn pop_annex_blocked(f: &mut FunctionBuilder, names: &[String]) {
        for name in names {
            let count = f.annex_blocked.get_mut(name).expect("scope name");
            *count -= 1;
            if *count == 0 {
                f.annex_blocked.remove(name);
            }
        }
    }
    pub(super) fn hoist_block(
        &mut self,
        f: &mut FunctionBuilder,
        bodies: &[&[Statement<'_>]],
    ) -> R<()> {
        let mut lexical = Vec::new();
        let mut functions = Vec::new();
        for body in bodies {
            lexical.extend(self.lexicals(body)?.into_iter().map(|binding| binding.name));
            for statement in *body {
                if let Some(function) = Self::block_function(statement) {
                    functions.push(self.function_name(function)?);
                }
            }
        }
        Self::push_annex_blocked(f, &lexical);
        // A declaration's own block function names do not suppress its bridge;
        // those same lexical names do suppress functions in nested blocks.
        for body in bodies {
            for statement in *body {
                if let Some(function) = Self::block_function(statement) {
                    self.annex_declaration(f, function)?;
                }
            }
        }
        Self::push_annex_blocked(f, &functions);
        for body in bodies {
            for statement in *body {
                if Self::block_function(statement).is_none() {
                    self.hoist(f, statement, false)?;
                }
            }
        }
        Self::pop_annex_blocked(f, &functions);
        Self::pop_annex_blocked(f, &lexical);
        Ok(())
    }
}
