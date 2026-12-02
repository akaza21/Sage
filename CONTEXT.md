# Sage workbench terminology

Sage is a durable desktop workbench for projects, files, and agent-backed
conversations. These terms keep product, protocol, and contributor discussions
aligned.

## Workbench

**Project**:
A durable top-level Sage unit containing one or more filesystem roots (including
Git repositories), its open resources, and its persistent Chats.
_Avoid_: Ambiguous "folder" when referring to the multi-root workbench container.

**Resource**:
A file or directory identified inside a Project by its owning root and relative
path.
_Avoid_: Absolute path, loose path.

**Chat**:
A persistent conversation that appears as a workbench tab and belongs to one
Project.
_Avoid_: Thread, session (in user-facing copy).

**Turn**:
One user prompt and the bounded agent activity and results produced for it.
_Avoid_: Message, request.

**Chat Fork**:
An explicit user action that branches a new Chat from an existing point in a
Chat's conversation history.

**Chat Handoff**:
An explicit user action that sends a previewed, bounded selection of context to
a target Chat as an ordinary prompt.
_Avoid_: Invisible context transfer.

## Harness integration

**Harness**:
An out-of-process agent host selected before a model and connected to Sage
through a supported protocol.
_Avoid_: Model, provider, in-process agent.

**Binding**:
The curated bridge that translates one admitted Harness protocol into Sage's
shared conversation model.
_Avoid_: Generic adapter.

**Harness Admission**:
Approval of one exact Harness artifact graph and its security, compatibility,
resource, and recovery evidence for use by a Sage build.
_Avoid_: Conflating mere PATH discovery with admission.

## Delivery

**Release Candidate**:
A packaged Sage build that satisfies the recorded feature boundary and
acceptance checks with at least one admitted Harness.
_Avoid_: Local green build, development checkout.
