use crate::{
    HarnessCatalog,
    catalog_definition::{self, CuratedProtocol, definition, safe_display_version},
    simulator_admission, simulator_in_catalog, version_details,
};
use sage_acp_core::{
    ANTIGRAVITY_SIGN_IN_AS_FILE_MIN_VERSION, ANTIGRAVITY_SIGN_IN_WITHOUT_BROWSER,
    known_harness_spec,
};
use sage_acp_service::ModelProvider;
use sage_acp_store::SIMULATOR_ID;
use sage_domain::harness::{HarnessDefinition, HarnessUnavailableReason};

const OWN_SIGN_IN_OVER_SSH: &str = "Over SSH, Antigravity needs its own sign-in on this host, also if you are signed in on its desktop. Once is enough.";

impl HarnessCatalog {
    fn registered_protocol(&self, harness_id: &str) -> CuratedProtocol<'_> {
        match self.registry.for_harness(harness_id) {
            Some(record) => match record.model_provider {
                ModelProvider::CodexAccount => CuratedProtocol::account_models(record.binding_id()),
                ModelProvider::ClaudeAdapter
                | ModelProvider::CuratedCliProbe
                | ModelProvider::NoAccountModels => CuratedProtocol::acp(Some(record.binding_id())),
            },
            None => CuratedProtocol::acp(None),
        }
    }

    pub fn definitions(&self) -> Vec<HarnessDefinition> {
        self.definitions_for(simulator_in_catalog())
    }

    pub fn onboarding_definitions(&self) -> Vec<HarnessDefinition> {
        let mut definitions = self.definitions();
        for definition in &mut definitions {
            if let Some(spec) = known_harness_spec(&definition.id) {
                definition.install_command = spec.install_command.map(str::to_owned);
                definition.config_dir_env_var = spec.config_dir_env_var.map(str::to_owned);
            }
            if let Some((installed, source)) = self.discovered_with_source(&definition.id) {
                definition.resolved_path =
                    Some(sage_acp_core::clean_display_path(&installed.executable));
                definition.binary_source = source.map(Into::into);
            }
        }
        definitions
    }

    pub(crate) fn definitions_for(&self, simulator_in_catalog: bool) -> Vec<HarnessDefinition> {
        let mut definitions = vec![
            definition(
                "codex",
                "Codex",
                "Launches the discovered local CLI through curated ACP integration.",
                self.codex_install_state().as_str(),
                "builtIn",
                self.registered_protocol("codex"),
            ),
            definition(
                "pi",
                "Pi",
                "Launches the discovered local Pi CLI over its RPC mode with read-only tools.",
                self.install_state("pi").as_str(),
                "builtIn",
                self.registered_protocol("pi"),
            ),
            definition(
                "gemini-cli",
                "Gemini CLI",
                "Discovers the local experimental ACP CLI; launch integration remains pending.",
                self.install_state("gemini-cli").as_str(),
                "builtIn",
                CuratedProtocol::acp(None),
            ),
            definition(
                "opencode",
                "OpenCode",
                "Launches the discovered local OpenCode CLI over its native ACP transport.",
                self.install_state("opencode").as_str(),
                "builtIn",
                self.registered_protocol("opencode"),
            ),
            definition(
                "cursor-agent",
                "Cursor Agent",
                "Discovers the local CLI; its Sage transport has not been characterised.",
                self.install_state("cursor-agent").as_str(),
                "builtIn",
                CuratedProtocol::acp(None),
            ),
            definition(
                "claude-code",
                "Claude Code",
                "Launches the discovered local Claude Code CLI over its Agent SDK protocol.",
                self.install_state("claude-code").as_str(),
                "builtIn",
                self.registered_protocol("claude-code"),
            ),
            definition(
                "antigravity",
                "Antigravity",
                "Launches the discovered local Antigravity CLI over its native ACP transport.",
                self.install_state("antigravity").as_str(),
                "builtIn",
                self.registered_protocol("antigravity"),
            ),
            definition(
                "oh-my-pi",
                "Oh My Pi",
                "Local CLI discovery; launch integration remains pending.",
                self.install_state("oh-my-pi").as_str(),
                "builtIn",
                CuratedProtocol::acp(None),
            ),
        ];
        definitions.extend(self.custom_acp_definitions());
        if let Some(install_state) = simulator_admission(simulator_in_catalog) {
            definitions.push(definition(
                SIMULATOR_ID,
                "Sage ACP Simulator",
                "Deterministic development harness for contract and recovery tests.",
                install_state.as_str(),
                "development",
                CuratedProtocol::legacy_simulator(),
            ));
        }
        self.annotate_discovery(definitions)
    }

    fn annotate_discovery(
        &self,
        mut definitions: Vec<HarnessDefinition>,
    ) -> Vec<HarnessDefinition> {
        for definition in &mut definitions {
            let spec = known_harness_spec(&definition.id);
            definition.brand = spec.and_then(|spec| spec.brand);
            definition.sign_in = spec.and_then(|spec| spec.sign_in).map(|sign_in| {
                sage_domain::harness::HarnessSignIn {
                    command: sign_in.command.into(),
                    hint: sign_in.hint.into(),
                    status_check: sign_in.status_check,
                    offered_methods: None,
                }
            });
            if let Some(discovered) = self.discovered(&definition.id) {
                definition.version = discovered.version.as_deref().and_then(safe_display_version);
            }
            version_details::annotate(definition, spec, &self.published);
            definition.update_command = definition
                .update
                .as_ref()
                .map(|u| u.command.clone())
                .or_else(|| spec.and_then(|s| s.update_command.map(str::to_owned)));
            definition.version_checking = self.discovered.is_version_checking(&definition.id);
            let Some(record) = self.registry.for_harness(&definition.id) else {
                if spec.is_some() {
                    definition.unavailable_reason = Some(HarnessUnavailableReason::ObservationOnly);
                    definition.sign_in = None;
                }
                continue;
            };
            if definition.id == "codex"
                && matches!(record.auth_provider, sage_acp_service::AuthProvider::None)
            {
                definition.sign_in = None;
            }
            catalog_definition::annotate_binding(definition, record);
            self.annotate_standard_acp_sign_in(definition, record);
        }
        definitions
    }

    fn annotate_standard_acp_sign_in(
        &self,
        definition: &mut HarnessDefinition,
        record: &sage_acp_service::BindingRecord,
    ) {
        let needs_own_sign_in =
            definition.id == "antigravity" && !sage_process::desktop::runs_on_the_desktop();
        if needs_own_sign_in && let Some(sign_in) = &mut definition.sign_in {
            sign_in.command = ANTIGRAVITY_SIGN_IN_WITHOUT_BROWSER.into();
            sign_in.hint = OWN_SIGN_IN_OVER_SSH.into();
        }
        let (notice, methods) = record.recorded_sign_in();
        if notice.is_none() && methods.is_empty() {
            return;
        }
        if needs_own_sign_in
            && definition.install_state == "available"
            && catalog_definition::is_below(
                definition.version.as_deref(),
                ANTIGRAVITY_SIGN_IN_AS_FILE_MIN_VERSION,
            )
        {
            definition.install_state = "unavailable".into();
            definition.unavailable_reason = Some(HarnessUnavailableReason::VersionTooOld);
            definition.minimum_version = Some(ANTIGRAVITY_SIGN_IN_AS_FILE_MIN_VERSION.into());
            definition.sign_in = None;
            return;
        }
        let offered = (!methods.is_empty()).then_some(methods);
        match &mut definition.sign_in {
            Some(sign_in) => {
                if let Some(notice) = notice.filter(|_| !needs_own_sign_in) {
                    sign_in.hint = notice;
                }
                sign_in.offered_methods = offered;
            }
            None => {
                definition.sign_in = Some(sage_domain::harness::HarnessSignIn {
                    command: String::new(),
                    hint: notice.unwrap_or_default(),
                    status_check: None,
                    offered_methods: offered,
                });
            }
        }
    }
}
