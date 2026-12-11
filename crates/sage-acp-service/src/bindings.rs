pub(crate) mod runtime {
    pub(crate) type NativeRuntime = sage_acp_core::NativeRuntime<
        sage_acp_runtime::chat_title::TitleScheduler,
        crate::service::catalog_capabilities::CatalogCapabilities,
    >;
}
