//! Module records: the import and export tables of a module body (ECMA-262
//! §16.2.1.7.1 ParseModule) and the declarations that bind its exports.
use super::*;
use crate::DiagnosticKind;

/// The name of a module body's entry function.
pub(super) const ENTRY: &str = "<module>";
/// The binding of an `export default` whose value has no name of its own.
const DEFAULT: &str = "*default*";

impl Compiler<'_> {
    fn module_syntax_error(&self, span: Span, message: &str) -> Diagnostic {
        let mut error = self.err(span, message);
        error.kind = DiagnosticKind::Syntax;
        error
    }
    /// The index of a ModuleRequest Record; equal specifiers with equal
    /// attributes share one.
    fn module_request(
        &self,
        module: &mut JsModule,
        source: &StringLiteral<'_>,
        with: Option<&WithClause<'_>>,
    ) -> R<u32> {
        let specifier = string_units(source.value.as_str(), source.lone_surrogates);
        let mut attributes: Vec<(Vec<u16>, Vec<u16>)> = Vec::new();
        for entry in with.iter().flat_map(|clause| &clause.with_entries) {
            let key = match &entry.key {
                ImportAttributeKey::Identifier(name) => name.name.as_str().encode_utf16().collect(),
                ImportAttributeKey::StringLiteral(literal) => {
                    string_units(literal.value.as_str(), literal.lone_surrogates)
                }
            };
            if attributes.iter().any(|(existing, _)| *existing == key) {
                return Err(self.module_syntax_error(entry.span, "duplicate import attribute"));
            }
            attributes.push((
                key,
                string_units(entry.value.value.as_str(), entry.value.lone_surrogates),
            ));
        }
        attributes.sort();
        if let Some(index) = module
            .requests
            .iter()
            .position(|request| request.specifier == specifier && request.attributes == attributes)
        {
            return Ok(index as u32);
        }
        if module.requests.len() >= 4096 {
            return Err(self.err(source.span, "module request limit exceeded"));
        }
        module.requests.push(JsModuleRequest {
            specifier,
            attributes,
        });
        Ok(module.requests.len() as u32 - 1)
    }
    /// Collects the module's requests, import entries and export entries.
    pub(super) fn module_tables(&self, body: &[Statement<'_>]) -> R<JsModule> {
        let mut module = JsModule::default();
        let local = |name: &str, local: &str| JsModuleExport::Local {
            name: name.to_owned(),
            local: local.to_owned(),
        };
        for statement in body {
            match statement {
                Statement::ImportDeclaration(import) => {
                    if import.phase.is_some() {
                        return Err(self.err(import.span, "import phases are not supported yet"));
                    }
                    let request = self.module_request(
                        &mut module,
                        &import.source,
                        import.with_clause.as_deref(),
                    )?;
                    for specifier in import.specifiers.iter().flatten() {
                        let (name, binding) = match specifier {
                            ImportDeclarationSpecifier::ImportSpecifier(specifier) => (
                                Some(specifier.imported.name().to_string()),
                                &specifier.local,
                            ),
                            ImportDeclarationSpecifier::ImportDefaultSpecifier(specifier) => {
                                (Some("default".to_owned()), &specifier.local)
                            }
                            ImportDeclarationSpecifier::ImportNamespaceSpecifier(specifier) => {
                                (None, &specifier.local)
                            }
                        };
                        module.imports.push(JsModuleImport {
                            request,
                            name,
                            local: binding.name.to_string(),
                        });
                    }
                }
                Statement::ExportAllDeclaration(export) => {
                    let request = self.module_request(
                        &mut module,
                        &export.source,
                        export.with_clause.as_deref(),
                    )?;
                    module.exports.push(match &export.exported {
                        Some(name) => JsModuleExport::Indirect {
                            name: name.name().to_string(),
                            request,
                            import: None,
                        },
                        None => JsModuleExport::Star { request },
                    });
                }
                Statement::ExportFromDeclaration(export) => {
                    let request = self.module_request(
                        &mut module,
                        &export.source,
                        export.with_clause.as_deref(),
                    )?;
                    for specifier in &export.specifiers {
                        module.exports.push(JsModuleExport::Indirect {
                            name: specifier.exported.name().to_string(),
                            request,
                            import: Some(specifier.local.name().to_string()),
                        });
                    }
                }
                Statement::ExportNamedDeclaration(export) => {
                    for specifier in &export.specifiers {
                        module.exports.push(local(
                            specifier.exported.name().as_str(),
                            specifier.local.name().as_str(),
                        ));
                    }
                }
                Statement::ExportDeclaration(export) => match &export.declaration {
                    Declaration::VariableDeclaration(declaration) => {
                        for item in &declaration.declarations {
                            for name in self.bound_names(&item.id)? {
                                module.exports.push(local(&name, &name));
                            }
                        }
                    }
                    Declaration::FunctionDeclaration(function) => {
                        let name = self.function_name(function)?;
                        module.exports.push(local(&name, &name));
                    }
                    Declaration::ClassDeclaration(class) => {
                        let name = class
                            .id
                            .as_ref()
                            .ok_or_else(|| self.err(class.span, "class declaration needs a name"))?
                            .name
                            .as_str();
                        module.exports.push(local(name, name));
                    }
                    _ => return Err(self.err(export.span, "unsupported export declaration")),
                },
                Statement::ExportDefaultDeclaration(export) => {
                    let name = match &export.declaration {
                        ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
                            function.id.as_ref().map(|id| id.name.as_str())
                        }
                        ExportDefaultDeclarationKind::ClassDeclaration(class) => {
                            class.id.as_ref().map(|id| id.name.as_str())
                        }
                        _ => None,
                    };
                    module
                        .exports
                        .push(local("default", name.unwrap_or(DEFAULT)));
                }
                _ => {}
            }
            if module.imports.len() + module.exports.len() > 65_536 {
                return Err(self.err(statement.span(), "module binding limit exceeded"));
            }
        }
        // A local export of an imported binding re-exports the original
        // binding. A namespace import stays a local binding of this module.
        for export in &mut module.exports {
            if let JsModuleExport::Local { name, local } = export
                && let Some(JsModuleImport {
                    request,
                    name: Some(import),
                    ..
                }) = module.imports.iter().find(|import| import.local == *local)
            {
                *export = JsModuleExport::Indirect {
                    name: std::mem::take(name),
                    request: *request,
                    import: Some(import.clone()),
                };
            }
        }
        Ok(module)
    }
    /// A top-level function declaration of a module body. It is instantiated
    /// when the module links, before any module of the graph evaluates.
    pub(super) fn module_function(
        &mut self,
        f: &FunctionBuilder,
        function: &Function<'_>,
    ) -> R<()> {
        let index = self.function(f, function)?;
        let name = match &function.id {
            Some(id) => id.name.to_string(),
            None => {
                self.functions[index as usize].name = "default".into();
                DEFAULT.to_owned()
            }
        };
        self.module
            .as_mut()
            .expect("module body")
            .functions
            .push((name, index));
        Ok(())
    }
    /// The lexical bindings an export statement declares.
    pub(super) fn export_lexicals(&self, statement: &Statement<'_>) -> R<Vec<JsLexicalBinding>> {
        let class = |class: &Class<'_>| {
            vec![JsLexicalBinding {
                name: class
                    .id
                    .as_ref()
                    .map_or_else(|| DEFAULT.to_owned(), |id| id.name.to_string()),
                mutable: true,
            }]
        };
        Ok(match statement {
            Statement::ExportDeclaration(export) => match &export.declaration {
                Declaration::VariableDeclaration(declaration) => {
                    self.lexical_declaration(declaration)?
                }
                Declaration::ClassDeclaration(declaration) => class(declaration),
                _ => Vec::new(),
            },
            Statement::ExportDefaultDeclaration(export) => match &export.declaration {
                ExportDefaultDeclarationKind::FunctionDeclaration(_) => Vec::new(),
                ExportDefaultDeclarationKind::ClassDeclaration(declaration) => class(declaration),
                _ => vec![JsLexicalBinding {
                    name: DEFAULT.to_owned(),
                    mutable: false,
                }],
            },
            _ => Vec::new(),
        })
    }
    pub(super) fn class_declaration(
        &mut self,
        f: &mut FunctionBuilder,
        class: &Class<'_>,
        span: Span,
    ) -> R<()> {
        let value = self.class_expression(f, class, None)?;
        let name = class
            .id
            .as_ref()
            .ok_or_else(|| self.err(class.span, "class declaration needs a name"))?
            .name
            .to_string();
        self.emit(f, I::InitializeName { name, src: value }, span)?;
        Ok(())
    }
    /// `export default`: a named declaration binds its own name; anything
    /// else initializes the `*default*` binding and is named "default".
    pub(super) fn export_default(
        &mut self,
        f: &mut FunctionBuilder,
        export: &ExportDefaultDeclaration<'_>,
    ) -> R<()> {
        let value = match &export.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(_) => return Ok(()),
            ExportDefaultDeclarationKind::ClassDeclaration(class) if class.id.is_some() => {
                return self.class_declaration(f, class, export.span);
            }
            ExportDefaultDeclarationKind::ClassDeclaration(class) => {
                self.class_expression(f, class, Some("default"))?
            }
            declaration => {
                let expression = declaration
                    .as_expression()
                    .ok_or_else(|| self.err(export.span, "unsupported default export"))?;
                self.named_initializer(f, expression, "default")?
            }
        };
        self.emit(
            f,
            I::InitializeName {
                name: DEFAULT.to_owned(),
                src: value,
            },
            export.span,
        )?;
        Ok(())
    }
}
