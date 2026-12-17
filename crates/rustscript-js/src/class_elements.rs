//! Class element collection precedes initialization. Private identifiers resolve
//! through captured private scopes, never ordinary String or Symbol properties.
use super::*;

impl Compiler<'_> {
    pub(super) fn private_place(
        &mut self,
        f: &mut FunctionBuilder,
        member: &PrivateFieldExpression<'_>,
    ) -> R<Place> {
        let object = self.expr(f, &member.object)?;
        if member.optional {
            self.chain_guard(f, object, member.span)?;
        }
        Ok(Place::Private {
            object,
            name: member.field.name.to_string(),
        })
    }

    pub(super) fn class_expression(
        &mut self,
        f: &mut FunctionBuilder,
        class: &Class<'_>,
        inferred: Option<&str>,
    ) -> R<u16> {
        let key = inferred
            .map(|name| self.text(f, name, class.span))
            .transpose()?;
        self.class_expression_key(f, class, key)
    }

    pub(super) fn class_expression_key(
        &mut self,
        f: &mut FunctionBuilder,
        class: &Class<'_>,
        inferred: Option<u16>,
    ) -> R<u16> {
        if !class.decorators.is_empty() {
            return Err(self.err(class.span, "class decorators are not supported yet"));
        }
        let mut names = BTreeSet::new();
        for element in &class.body.body {
            let key = match element {
                ClassElement::MethodDefinition(method) if method.decorators.is_empty() => {
                    Some(&method.key)
                }
                ClassElement::PropertyDefinition(field) if field.decorators.is_empty() => {
                    Some(&field.key)
                }
                ClassElement::StaticBlock(_) => None,
                _ => return Err(self.err(element.span(), "unsupported or decorated class element")),
            };
            if let Some(PropertyKey::PrivateIdentifier(id)) = key {
                // Semantic admission already validates duplicate private names,
                // including the sole permitted getter/setter pairing.
                names.insert(id.name.to_string());
            }
        }
        let inner_name = class.id.as_ref().map(|id| id.name.to_string());
        let entered = self.enter_lexicals(
            f,
            inner_name
                .iter()
                .map(|name| JsLexicalBinding {
                    name: name.clone(),
                    mutable: false,
                })
                .collect(),
            class.span,
        )?;
        // Heritage captures the surrounding private environment, not the new
        // class's private bindings; the class lexical name is already in TDZ.
        let superclass = class
            .heritage
            .as_ref()
            .map(|h| self.class_strict_expression(f, &h.expression))
            .transpose()?;
        let superclass_prototype = if let Some(superclass) = superclass {
            self.emit(f, I::ValidateClassHeritage { superclass }, class.span)?;
            let prototype = self.constant(f, C::Null, class.span)?;
            let present = self.reg(f, class.span)?;
            self.emit(
                f,
                I::Binary {
                    dst: present,
                    op: B::StrictNotEqual,
                    left: superclass,
                    right: prototype,
                },
                class.span,
            )?;
            let skip = self.emit(
                f,
                I::JumpIfFalse {
                    condition: present,
                    target: 0,
                },
                class.span,
            )?;
            let key = self.text(f, "prototype", class.span)?;
            self.emit(
                f,
                I::GetProperty {
                    dst: prototype,
                    object: superclass,
                    key,
                },
                class.span,
            )?;
            Self::patch(f, skip, f.function.code.len());
            Some(prototype)
        } else {
            None
        };
        let private_scope = !names.is_empty();
        if private_scope {
            if f.scopes >= 256 {
                return Err(self.err(class.span, "lexical scope depth exceeded"));
            }
            self.emit(
                f,
                I::EnterPrivateScope {
                    names: names.into_iter().collect(),
                },
                class.span,
            )?;
            f.scopes += 1;
        }
        let constructor = class.body.body.iter().find_map(|element| match element {
            ClassElement::MethodDefinition(method)
                if method.kind == MethodDefinitionKind::Constructor =>
            {
                Some(method)
            }
            _ => None,
        });
        let constructor = if let Some(constructor) = constructor {
            let strict = f.function.strict;
            f.function.strict = true;
            self.source_override = Some(class.span);
            let result = self.function(f, &constructor.value);
            f.function.strict = strict;
            result?
        } else {
            if self.functions.len() >= self.limits.functions {
                return Err(self.err(class.span, "JavaScript function limit exceeded"));
            }
            let index = self.functions.len() as u32;
            self.functions
                .push(Self::empty(String::new(), vec![], true));
            self.spans.push(Some((class.span.start, class.span.end)));
            let mut builder = FunctionBuilder {
                function: Self::empty(String::new(), vec![], true),
                await_allowed: false,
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
            let value = self.reg(&mut builder, class.span)?;
            if superclass.is_some() {
                self.emit(&mut builder, I::ForwardSuper { dst: value }, class.span)?;
            } else {
                self.emit(
                    &mut builder,
                    I::Constant {
                        dst: value,
                        value: C::Undefined,
                    },
                    class.span,
                )?;
            }
            self.emit(&mut builder, I::Return { value }, class.span)?;
            self.functions[index as usize] = builder.function;
            index
        };
        let dst = self.reg(f, class.span)?;
        let name = inner_name.clone().unwrap_or_default();
        let instruction =
            if let (Some(superclass), Some(prototype)) = (superclass, superclass_prototype) {
                I::ClassWithPrototype {
                    dst,
                    constructor,
                    name,
                    superclass,
                    prototype,
                }
            } else {
                I::Class {
                    dst,
                    constructor,
                    name,
                    superclass: None,
                }
            };
        self.emit(f, instruction, class.span)?;
        if inner_name.is_none()
            && let Some(key) = inferred
        {
            // NamedEvaluation must precede static initializers, including an
            // anonymous class used as another field's initializer.
            self.emit(
                f,
                I::SetFunctionName {
                    function: dst,
                    key,
                    kind: JsClassMethodKind::Method,
                },
                class.span,
            )?;
        }
        for element in &class.body.body {
            match element {
                ClassElement::MethodDefinition(method) => {
                    if method.kind == MethodDefinitionKind::Constructor {
                        continue;
                    }
                    let private = if let PropertyKey::PrivateIdentifier(id) = &method.key {
                        Some(id.name.to_string())
                    } else {
                        None
                    };
                    let key = if private.is_none() {
                        Some(self.class_key(f, &method.key, method.computed)?)
                    } else {
                        None
                    };
                    let strict = f.function.strict;
                    f.function.strict = true;
                    self.source_override = Some(self.method_source(method));
                    let result = self.function(f, &method.value);
                    f.function.strict = strict;
                    let function = result?;
                    let kind = match method.kind {
                        MethodDefinitionKind::Method => JsClassMethodKind::Method,
                        MethodDefinitionKind::Get => JsClassMethodKind::Getter,
                        MethodDefinitionKind::Set => JsClassMethodKind::Setter,
                        MethodDefinitionKind::Constructor => unreachable!(),
                    };
                    let instruction = if let Some(name) = private {
                        I::ClassPrivateMethod {
                            class: dst,
                            name,
                            function,
                            kind,
                            is_static: method.r#static,
                        }
                    } else {
                        I::ClassMethod {
                            class: dst,
                            key: key.expect("public method key"),
                            function,
                            kind,
                            is_static: method.r#static,
                        }
                    };
                    self.emit(f, instruction, method.span)?;
                }
                ClassElement::PropertyDefinition(field) => {
                    let is_private = matches!(field.key, PropertyKey::PrivateIdentifier(_));
                    let key = if let PropertyKey::PrivateIdentifier(id) = &field.key {
                        self.text(f, id.name.as_str(), id.span)?
                    } else {
                        self.class_key(f, &field.key, field.computed)?
                    };
                    let initializer = field
                        .value
                        .as_ref()
                        .map(|value| self.field_initializer(value))
                        .transpose()?;
                    self.emit(
                        f,
                        I::ClassField {
                            class: dst,
                            key,
                            initializer,
                            is_static: field.r#static,
                            is_private,
                        },
                        field.span,
                    )?;
                }
                ClassElement::StaticBlock(block) => {
                    let function =
                        self.body(String::new(), vec![], &block.body, true, block.span)?;
                    self.emit(
                        f,
                        I::ClassStaticBlock {
                            class: dst,
                            function,
                        },
                        block.span,
                    )?;
                }
                _ => unreachable!("class elements admitted above"),
            }
        }
        if let Some(name) = inner_name {
            self.emit(f, I::InitializeName { name, src: dst }, class.span)?;
        }
        self.emit(f, I::ClassInitialize { class: dst }, class.span)?;
        self.leave_lexicals(f, private_scope, class.span)?;
        self.leave_lexicals(f, entered, class.span)?;
        Ok(dst)
    }

    /// A method's source text starts after any `static` keyword.
    fn method_source(&self, method: &MethodDefinition<'_>) -> Span {
        let mut span = method.span;
        if method.r#static {
            let text = &self.source[span.start as usize..span.end as usize];
            let rest = text.strip_prefix("static").unwrap_or(text);
            let mut skipped = text.len() - rest.len();
            loop {
                let rest = &text[skipped..];
                let trimmed = rest.trim_start();
                skipped += rest.len() - trimmed.len();
                let rest = &text[skipped..];
                if rest.starts_with("//") {
                    skipped += rest
                        .find(['\n', '\r', '\u{2028}', '\u{2029}'])
                        .unwrap_or(rest.len());
                } else if let Some(comment) = rest.strip_prefix("/*") {
                    skipped += comment.find("*/").map_or(rest.len(), |end| end + 4);
                } else {
                    break;
                }
            }
            span.start += skipped as u32;
        }
        span
    }

    fn field_initializer(&mut self, expression: &Expression<'_>) -> R<u32> {
        let span = expression.span();
        if self.functions.len() >= self.limits.functions {
            return Err(self.err(span, "JavaScript function limit exceeded"));
        }
        let index = self.functions.len() as u32;
        let params = vec!["[[fieldKey]]".into()];
        self.functions
            .push(Self::empty(String::new(), params.clone(), true));
        self.spans.push(None);
        let mut builder = FunctionBuilder {
            function: Self::empty(String::new(), params, true),
            await_allowed: false,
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
        let key = self.reg(&mut builder, span)?;
        self.emit(
            &mut builder,
            I::GetName {
                dst: key,
                name: "[[fieldKey]]".into(),
            },
            span,
        )?;
        let value = if let Expression::ClassExpression(class) = expression.get_inner_expression()
            && class.id.is_none()
        {
            self.class_expression_key(&mut builder, class, Some(key))?
        } else {
            let value = self.expr(&mut builder, expression)?;
            let anonymous = match expression.get_inner_expression() {
                Expression::FunctionExpression(function) => function.id.is_none(),
                Expression::ArrowFunctionExpression(_) => true,
                _ => false,
            };
            if anonymous {
                self.emit(
                    &mut builder,
                    I::SetFunctionName {
                        function: value,
                        key,
                        kind: JsClassMethodKind::Method,
                    },
                    span,
                )?;
            }
            value
        };
        self.emit(&mut builder, I::Return { value }, span)?;
        self.functions[index as usize] = builder.function;
        Ok(index)
    }
}
