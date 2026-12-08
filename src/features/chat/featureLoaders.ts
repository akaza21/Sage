export const loadChatSurface = () => import("./ChatSurface");
export const loadAgentChatRuntime = () => import("./AgentChatRuntime");
export const loadNewChatDraftSurface = () =>
  import("./home/NewChatDraftSurface");
export const loadCreateProjectDialog = () =>
  import("./home/CreateProjectDialog");
export const loadMermaidFigure = () => import("./acp/turns/MermaidFigure");
export const loadChatEditSummary = () => import("./acp/turns/chatEditSummary");
export const loadImportedHistory = () =>
  import("./conversation/ImportedHistory");
export const loadTranscriptInteractions = () =>
  import("./transcript/TranscriptInteractions");
export const loadFieldDictationMic = () => import("./voice/FieldDictationMic");
export const loadChatArchiveStateActions = () =>
  import("./state/chatArchiveActions");
export const loadOpenAgentInEditor = () => import("./state/openAgentInEditor");
export const loadRendererRecreationPacket = () =>
  import("./acp/projection/rendererRecreationPacket");
