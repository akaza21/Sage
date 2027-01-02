use sage_domain::project::ProjectSummary;
use sage_gpui_core::runtime::BackendRuntime;
use sage_test_support::TestTempDir;

pub(crate) struct ProjectWithChat {
    pub(crate) runtime: BackendRuntime,
    pub(crate) project: ProjectSummary,
    pub(crate) chat: String,
    pub(crate) folder: TestTempDir,
}

impl ProjectWithChat {
    pub(crate) fn new() -> Self {
        let folder = TestTempDir::new("sage-project-with-chat");
        let repo = folder.join("repo");
        std::fs::create_dir(&repo).expect("create repo");
        let runtime = BackendRuntime::open_in(folder.join("profile")).expect("open runtime");
        let created = runtime.create_project(&repo).expect("create project");
        let project = created.project.expect("project");
        let chat = runtime.create_chat(&project.id).expect("create chat");
        Self {
            runtime,
            project,
            chat,
            folder,
        }
    }
}
