//! Authored binding/assignment patterns share ordinary property operations and
//! private iterator records. No mutable global helper implements binding work.
use super::*;

enum PatternPlace {
    Name(u16),
    Property(Place),
}

impl Compiler<'_> {
    pub(super) fn bound_names(&self, pattern: &BindingPattern<'_>) -> R<Vec<String>> {
        let mut names = Vec::new();
        self.collect_bound_names(pattern, &mut names, 0)?;
        Ok(names)
    }

    fn collect_bound_names(
        &self,
        pattern: &BindingPattern<'_>,
        names: &mut Vec<String>,
        depth: usize,
    ) -> R<()> {
        if depth >= self.limits.lowering_depth {
            return Err(self.err(pattern.span(), "JavaScript lowering depth limit exceeded"));
        }
        match pattern {
            BindingPattern::BindingIdentifier(id) => names.push(id.name.to_string()),
            BindingPattern::AssignmentPattern(p) => {
                self.collect_bound_names(&p.left, names, depth + 1)?;
            }
            BindingPattern::ObjectPattern(p) => {
                for property in &p.properties {
                    self.collect_bound_names(&property.value, names, depth + 1)?;
                }
                if let Some(rest) = &p.rest {
                    self.collect_bound_names(&rest.argument, names, depth + 1)?;
                }
            }
            BindingPattern::ArrayPattern(p) => {
                for element in p.elements.iter().flatten() {
                    self.collect_bound_names(element, names, depth + 1)?;
                }
                if let Some(rest) = &p.rest {
                    self.collect_bound_names(&rest.argument, names, depth + 1)?;
                }
            }
        }
        Ok(())
    }

    fn pattern_expressions(&self, pattern: &BindingPattern<'_>, depth: usize) -> R<bool> {
        if depth >= self.limits.lowering_depth {
            return Err(self.err(pattern.span(), "JavaScript lowering depth limit exceeded"));
        }
        Ok(match pattern {
            BindingPattern::BindingIdentifier(_) => false,
            BindingPattern::AssignmentPattern(_) => true,
            BindingPattern::ArrayPattern(p) => {
                let mut found = false;
                for element in p.elements.iter().flatten() {
                    found |= self.pattern_expressions(element, depth + 1)?;
                }
                if let Some(rest) = &p.rest {
                    found |= self.pattern_expressions(&rest.argument, depth + 1)?;
                }
                found
            }
            BindingPattern::ObjectPattern(p) => {
                let mut found = false;
                for property in &p.properties {
                    found |= property.computed
                        || self.pattern_expressions(&property.value, depth + 1)?;
                }
                if let Some(rest) = &p.rest {
                    found |= self.pattern_expressions(&rest.argument, depth + 1)?;
                }
                found
            }
        })
    }

    pub(super) fn parameter_metadata(
        &self,
        parameters: &FormalParameters<'_>,
        body: &[Statement<'_>],
    ) -> R<(Vec<String>, Option<JsParameterPlan>)> {
        let simple = parameters.rest.is_none()
            && parameters.items.iter().all(|p| {
                p.initializer.is_none() && matches!(p.pattern, BindingPattern::BindingIdentifier(_))
            });
        let mut names = Vec::new();
        let mut has_expressions = false;
        for parameter in &parameters.items {
            names.extend(self.bound_names(&parameter.pattern)?);
            has_expressions |= parameter.initializer.is_some()
                || self.pattern_expressions(&parameter.pattern, 0)?;
        }
        if let Some(rest) = &parameters.rest {
            names.extend(self.bound_names(&rest.rest.argument)?);
            has_expressions |= self.pattern_expressions(&rest.rest.argument, 0)?;
        }
        if simple {
            return Ok((names, None));
        }
        let mut unique = BTreeSet::new();
        names.retain(|name| unique.insert(name.clone()));
        let mut body_functions = Vec::new();
        for statement in body {
            if let Some(function) = Self::block_function(statement) {
                let name = self.function_name(function)?;
                if !body_functions.contains(&name) {
                    body_functions.push(name);
                }
            }
        }
        let expected_length = parameters
            .items
            .iter()
            .position(|parameter| parameter.initializer.is_some())
            .unwrap_or(parameters.items.len());
        Ok((
            names,
            Some(JsParameterPlan {
                has_expressions,
                expected_length: expected_length as u32,
                body_functions,
            }),
        ))
    }

    pub(super) fn parameter_prologue(
        &mut self,
        f: &mut FunctionBuilder,
        parameters: &FormalParameters<'_>,
    ) -> R<()> {
        if f.function.parameter_plan.is_none() {
            return Ok(());
        }
        for (index, parameter) in parameters.items.iter().enumerate() {
            let value = self.reg(f, parameter.span)?;
            self.emit(
                f,
                I::GetArgument {
                    dst: value,
                    index: index as u32,
                },
                parameter.span,
            )?;
            let value = if let Some(initializer) = &parameter.initializer {
                let name = if let BindingPattern::BindingIdentifier(id) = &parameter.pattern {
                    Some(id.name.as_str())
                } else {
                    None
                };
                self.default_binding_value(f, value, initializer, name)?
            } else {
                value
            };
            self.binding(f, &parameter.pattern, value, true)?;
        }
        if let Some(rest) = &parameters.rest {
            let value = self.reg(f, rest.span)?;
            self.emit(
                f,
                I::RestArguments {
                    dst: value,
                    start: parameters.items.len() as u32,
                },
                rest.span,
            )?;
            self.binding(f, &rest.rest.argument, value, true)?;
        }
        self.emit(f, I::EnterFunctionBody, parameters.span)?;
        Ok(())
    }

    fn default_binding_value(
        &mut self,
        f: &mut FunctionBuilder,
        value: u16,
        initializer: &Expression<'_>,
        name: Option<&str>,
    ) -> R<u16> {
        let span = initializer.span();
        let result = self.reg(f, span)?;
        self.emit(
            f,
            I::Move {
                dst: result,
                src: value,
            },
            span,
        )?;
        let undefined = self.constant(f, C::Undefined, span)?;
        let absent = self.reg(f, span)?;
        self.emit(
            f,
            I::Binary {
                dst: absent,
                op: B::StrictEqual,
                left: value,
                right: undefined,
            },
            span,
        )?;
        let skip = self.emit(
            f,
            I::JumpIfFalse {
                condition: absent,
                target: 0,
            },
            span,
        )?;
        let replacement = if let Some(name) = name {
            self.named_initializer(f, initializer, name)?
        } else {
            self.expr(f, initializer)?
        };
        self.emit(
            f,
            I::Move {
                dst: result,
                src: replacement,
            },
            span,
        )?;
        Self::patch(f, skip, f.function.code.len());
        Ok(result)
    }

    pub(super) fn binding(
        &mut self,
        f: &mut FunctionBuilder,
        pattern: &BindingPattern<'_>,
        value: u16,
        initialize: bool,
    ) -> R<()> {
        // A direct var/loop-head identifier has no intervening observable work.
        // Preserve the compact existing path; pattern callers capture before
        // their Get/step/default through prepared_binding instead.
        if !initialize && let BindingPattern::BindingIdentifier(id) = pattern {
            if self.with_depth > 0 {
                let place = self.name_place(f, id.name.as_str(), id.span)?;
                return self.store(f, place, value, id.span);
            }
            self.emit(
                f,
                I::SetName {
                    name: id.name.to_string(),
                    src: value,
                },
                id.span,
            )?;
            return Ok(());
        }
        self.depth += 1;
        if self.depth > self.limits.lowering_depth {
            return Err(self.err(pattern.span(), "JavaScript lowering depth limit exceeded"));
        }
        let reference = self.binding_reference(f, pattern, initialize)?;
        let result = self.binding_inner(f, pattern, value, initialize, reference);
        self.depth -= 1;
        result
    }

    fn binding_inner(
        &mut self,
        f: &mut FunctionBuilder,
        pattern: &BindingPattern<'_>,
        value: u16,
        initialize: bool,
        reference: Option<u16>,
    ) -> R<()> {
        let span = pattern.span();
        match pattern {
            BindingPattern::BindingIdentifier(id) => {
                let name = id.name.to_string();
                self.emit(
                    f,
                    if initialize {
                        I::InitializeName { name, src: value }
                    } else {
                        I::StoreNameReference {
                            reference: reference.expect("assignment binding reference"),
                            src: value,
                        }
                    },
                    span,
                )?;
            }
            BindingPattern::AssignmentPattern(p) => {
                let name = if let BindingPattern::BindingIdentifier(id) = &p.left {
                    Some(id.name.as_str())
                } else {
                    None
                };
                let value = self.default_binding_value(f, value, &p.right, name)?;
                self.prepared_binding(f, &p.left, value, initialize, reference)?;
            }
            BindingPattern::ObjectPattern(p) => {
                self.emit(f, I::RequireObjectCoercible { value }, span)?;
                let mut excluded = Vec::new();
                for property in &p.properties {
                    let key = self.key(f, &property.key)?;
                    let reference = self.binding_reference(f, &property.value, initialize)?;
                    let item = self.reg(f, property.span)?;
                    self.emit(
                        f,
                        I::GetProperty {
                            dst: item,
                            object: value,
                            key,
                        },
                        property.span,
                    )?;
                    self.prepared_binding(f, &property.value, item, initialize, reference)?;
                    excluded.push(key);
                }
                if let Some(rest) = &p.rest {
                    let reference = self.binding_reference(f, &rest.argument, initialize)?;
                    let target = self.object_rest(f, value, excluded, rest.span)?;
                    self.prepared_binding(f, &rest.argument, target, initialize, reference)?;
                }
            }
            BindingPattern::ArrayPattern(p) => {
                let (iterator, finalizer) = self.binding_iterator(f, value, span)?;
                for element in &p.elements {
                    if let Some(element) = element {
                        let reference = self.binding_reference(f, element, initialize)?;
                        let item = self.binding_next(f, iterator, element.span())?;
                        self.prepared_binding(f, element, item, initialize, reference)?;
                    } else {
                        let dst = self.reg(f, span)?;
                        self.emit(f, I::IteratorSkip { dst, iterator }, span)?;
                    }
                }
                if let Some(rest) = &p.rest {
                    let reference = self.binding_reference(f, &rest.argument, initialize)?;
                    let items = self.binding_rest_array(f, iterator, rest.span)?;
                    self.prepared_binding(f, &rest.argument, items, initialize, reference)?;
                }
                self.finish_binding_iterator(f, iterator, finalizer, span)?;
            }
        }
        Ok(())
    }

    fn resolve_binding_name(&mut self, f: &mut FunctionBuilder, name: &str, span: Span) -> R<u16> {
        if self.with_depth > 0 {
            return self.with_reference(f, name, span);
        }
        let dst = self.reg(f, span)?;
        self.emit(
            f,
            I::ResolveNameReference {
                dst,
                name: name.to_owned(),
            },
            span,
        )?;
        Ok(dst)
    }

    fn binding_reference(
        &mut self,
        f: &mut FunctionBuilder,
        pattern: &BindingPattern<'_>,
        initialize: bool,
    ) -> R<Option<u16>> {
        if initialize {
            return Ok(None);
        }
        let identifier = match pattern {
            BindingPattern::BindingIdentifier(id) => Some(id),
            BindingPattern::AssignmentPattern(p) => match &p.left {
                BindingPattern::BindingIdentifier(id) => Some(id),
                _ => None,
            },
            _ => None,
        };
        identifier
            .map(|id| self.resolve_binding_name(f, id.name.as_str(), id.span))
            .transpose()
    }

    fn prepared_binding(
        &mut self,
        f: &mut FunctionBuilder,
        pattern: &BindingPattern<'_>,
        value: u16,
        initialize: bool,
        reference: Option<u16>,
    ) -> R<()> {
        self.depth += 1;
        if self.depth > self.limits.lowering_depth {
            return Err(self.err(pattern.span(), "JavaScript lowering depth limit exceeded"));
        }
        let result = self.binding_inner(f, pattern, value, initialize, reference);
        self.depth -= 1;
        result
    }

    fn object_rest(
        &mut self,
        f: &mut FunctionBuilder,
        source: u16,
        excluded: Vec<u16>,
        span: Span,
    ) -> R<u16> {
        let target = self.reg(f, span)?;
        self.emit(f, I::Object { dst: target }, span)?;
        self.emit(
            f,
            I::CopyDataPropertiesExcept {
                target,
                source,
                excluded,
            },
            span,
        )?;
        Ok(target)
    }

    fn binding_iterator(
        &mut self,
        f: &mut FunctionBuilder,
        value: u16,
        span: Span,
    ) -> R<(u16, usize)> {
        let iterator = self.reg(f, span)?;
        self.emit(
            f,
            I::GetIterator {
                dst: iterator,
                value,
            },
            span,
        )?;
        let finalizer = self.emit(f, I::PushFinally { target: 0 }, span)?;
        f.handlers += 1;
        Ok((iterator, finalizer))
    }

    fn finish_binding_iterator(
        &mut self,
        f: &mut FunctionBuilder,
        iterator: u16,
        finalizer: usize,
        span: Span,
    ) -> R<()> {
        let resume = self.emit(f, I::RunFinally { resume: 0 }, span)?;
        Self::patch(f, finalizer, f.function.code.len());
        self.emit(f, I::IteratorClose { iterator }, span)?;
        self.emit(f, I::EndFinally, span)?;
        f.handlers -= 1;
        Self::patch(f, resume, f.function.code.len());
        Ok(())
    }

    fn binding_next(&mut self, f: &mut FunctionBuilder, iterator: u16, span: Span) -> R<u16> {
        let item = self.constant(f, C::Undefined, span)?;
        let available = self.reg(f, span)?;
        self.emit(
            f,
            I::IteratorStep {
                dst: available,
                iterator,
            },
            span,
        )?;
        let exhausted = self.emit(
            f,
            I::JumpIfFalse {
                condition: available,
                target: 0,
            },
            span,
        )?;
        self.emit(
            f,
            I::IteratorValue {
                dst: item,
                iterator,
            },
            span,
        )?;
        Self::patch(f, exhausted, f.function.code.len());
        Ok(item)
    }

    fn binding_rest_array(&mut self, f: &mut FunctionBuilder, iterator: u16, span: Span) -> R<u16> {
        let array = self.reg(f, span)?;
        self.emit(
            f,
            I::Array {
                dst: array,
                items: vec![],
            },
            span,
        )?;
        let index = self.constant(f, C::Number(0.0), span)?;
        let one = self.constant(f, C::Number(1.0), span)?;
        let next = f.function.code.len();
        let available = self.reg(f, span)?;
        self.emit(
            f,
            I::IteratorStep {
                dst: available,
                iterator,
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
        let item = self.reg(f, span)?;
        self.emit(
            f,
            I::IteratorValue {
                dst: item,
                iterator,
            },
            span,
        )?;
        self.emit(
            f,
            I::DefineDataProperty {
                object: array,
                key: index,
                value: item,
            },
            span,
        )?;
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
        self.emit(f, I::Jump { target: next }, span)?;
        Self::patch(f, end, f.function.code.len());
        Ok(array)
    }

    pub(super) fn assignment_pattern(
        &mut self,
        f: &mut FunctionBuilder,
        target: &AssignmentTarget<'_>,
        value: u16,
    ) -> R<()> {
        self.depth += 1;
        if self.depth > self.limits.lowering_depth {
            return Err(self.err(target.span(), "JavaScript lowering depth limit exceeded"));
        }
        let result = self.assignment_pattern_inner(f, target, value);
        self.depth -= 1;
        result
    }

    fn assignment_pattern_inner(
        &mut self,
        f: &mut FunctionBuilder,
        target: &AssignmentTarget<'_>,
        value: u16,
    ) -> R<()> {
        let span = target.span();
        match target {
            AssignmentTarget::ArrayAssignmentTarget(p) => {
                let (iterator, finalizer) = self.binding_iterator(f, value, span)?;
                for element in &p.elements {
                    if let Some(element) = element {
                        let (target, initializer) = Self::assignment_default(element);
                        let place = self.pattern_assignment_place(f, target)?;
                        let item = self.binding_next(f, iterator, element.span())?;
                        self.assign_pattern_item(f, target, place, item, initializer)?;
                    } else {
                        let dst = self.reg(f, span)?;
                        self.emit(f, I::IteratorSkip { dst, iterator }, span)?;
                    }
                }
                if let Some(rest) = &p.rest {
                    let place = self.pattern_assignment_place(f, &rest.target)?;
                    let items = self.binding_rest_array(f, iterator, rest.span)?;
                    self.assign_pattern_item(f, &rest.target, place, items, None)?;
                }
                self.finish_binding_iterator(f, iterator, finalizer, span)?;
            }
            AssignmentTarget::ObjectAssignmentTarget(p) => {
                self.emit(f, I::RequireObjectCoercible { value }, span)?;
                let mut excluded = Vec::new();
                for property in &p.properties {
                    match property {
                        AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(p) => {
                            let key = self.text(f, p.binding.name.as_str(), p.span)?;
                            let reference =
                                self.resolve_binding_name(f, p.binding.name.as_str(), p.span)?;
                            let item = self.reg(f, p.span)?;
                            self.emit(
                                f,
                                I::GetProperty {
                                    dst: item,
                                    object: value,
                                    key,
                                },
                                p.span,
                            )?;
                            let item = if let Some(initializer) = &p.init {
                                self.default_binding_value(
                                    f,
                                    item,
                                    initializer,
                                    Some(p.binding.name.as_str()),
                                )?
                            } else {
                                item
                            };
                            self.emit(
                                f,
                                I::StoreNameReference {
                                    reference,
                                    src: item,
                                },
                                p.span,
                            )?;
                            excluded.push(key);
                        }
                        AssignmentTargetProperty::AssignmentTargetPropertyProperty(p) => {
                            let key = self.key(f, &p.name)?;
                            let (target, initializer) = Self::assignment_default(&p.binding);
                            let place = self.pattern_assignment_place(f, target)?;
                            let item = self.reg(f, p.span)?;
                            self.emit(
                                f,
                                I::GetProperty {
                                    dst: item,
                                    object: value,
                                    key,
                                },
                                p.span,
                            )?;
                            self.assign_pattern_item(f, target, place, item, initializer)?;
                            excluded.push(key);
                        }
                    }
                }
                if let Some(rest) = &p.rest {
                    let place = self.pattern_assignment_place(f, &rest.target)?;
                    let object = self.object_rest(f, value, excluded, rest.span)?;
                    self.assign_pattern_item(f, &rest.target, place, object, None)?;
                }
            }
            _ => {
                let place = self.assignment_place(f, target)?;
                self.store(f, place, value, span)?;
            }
        }
        Ok(())
    }

    fn assignment_default<'a, 'b>(
        element: &'b AssignmentTargetMaybeDefault<'a>,
    ) -> (&'b AssignmentTarget<'a>, Option<&'b Expression<'a>>) {
        match element {
            AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(p) => {
                (&p.binding, Some(&p.init))
            }
            _ => (
                element
                    .as_assignment_target()
                    .expect("assignment target variant"),
                None,
            ),
        }
    }

    fn pattern_assignment_place(
        &mut self,
        f: &mut FunctionBuilder,
        target: &AssignmentTarget<'_>,
    ) -> R<Option<PatternPlace>> {
        if matches!(
            target,
            AssignmentTarget::ArrayAssignmentTarget(_)
                | AssignmentTarget::ObjectAssignmentTarget(_)
        ) {
            return Ok(None);
        }
        if let AssignmentTarget::AssignmentTargetIdentifier(id) = target {
            let reference = self.resolve_binding_name(f, id.name.as_str(), target.span())?;
            return Ok(Some(PatternPlace::Name(reference)));
        }
        let place = self.assignment_place(f, target)?;
        Ok(Some(match place {
            Place::Name(_) | Place::With { .. } => {
                unreachable!("identifier targets are resolved above")
            }
            // Property access evaluation captures the raw key value. PutValue
            // checks the base and converts that key only after Get/defaults.
            place => PatternPlace::Property(place),
        }))
    }

    fn assign_pattern_item(
        &mut self,
        f: &mut FunctionBuilder,
        target: &AssignmentTarget<'_>,
        place: Option<PatternPlace>,
        value: u16,
        initializer: Option<&Expression<'_>>,
    ) -> R<()> {
        let value = if let Some(initializer) = initializer {
            let name = if let AssignmentTarget::AssignmentTargetIdentifier(id) = target {
                Some(id.name.as_str())
            } else {
                None
            };
            self.default_binding_value(f, value, initializer, name)?
        } else {
            value
        };
        match place {
            Some(PatternPlace::Name(reference)) => {
                self.emit(
                    f,
                    I::StoreNameReference {
                        reference,
                        src: value,
                    },
                    target.span(),
                )?;
                Ok(())
            }
            Some(PatternPlace::Property(place)) => self.store(f, place, value, target.span()),
            None => self.assignment_pattern(f, target, value),
        }
    }
}
