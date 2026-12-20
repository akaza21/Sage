//! Artifact-sandbox-only text selection & persistent annotation mark bridge (`PR-06c`, `VQ1`).

use std::rc::Rc;

use gpui::{App, Context, KeyDownEvent, Pixels, Point};
use serde_json::{Value, json};

use super::BrowserPane;
use super::chromium::{CdpError, ChromiumSession, FrameSnapshot};
pub use super::viewport_hygiene::SandboxAnnotationMark;
use super::viewport_hygiene::should_forward_hover_move;
use super::warm_start::{SelectionIntent, WorkerCommand};
use crate::ui::copy_and_toast;

/// Longest selection (in chars) the bridge forwards to the clipboard or an annotation quote.
pub const MAX_SANDBOX_SELECTION_CHARS: usize = 4000;
/// Maximum persisted annotation marks synced into one sandboxed HTML document.
pub const MAX_SANDBOX_MARKS: usize = 64;

const WALK_TEXT_JS: &str = "const BLK=/^(P|DIV|LI|TR|TD|TH|H[1-6]|BLOCKQUOTE|PRE|SECTION|ARTICLE|HEADER|FOOTER|MAIN|ASIDE|DT|DD|FIGCAPTION|CAPTION|BODY)$/;const SKIP=/^(SCRIPT|STYLE|NOSCRIPT|TEMPLATE|TEXTAREA|TITLE)$/;const cBlk=(n)=>{let e=n.parentElement;while(e&&!BLK.test(e.tagName))e=e.parentElement;return e||document.body;};const walk=(root)=>{let norm='',prev=null,ws=true;const map=[];const tw=document.createTreeWalker(root,NodeFilter.SHOW_TEXT,{acceptNode(n){let e=n.parentElement;while(e&&e!==root){if(SKIP.test(e.tagName)||e.getAttribute('data-sage-internal')==='1')return NodeFilter.FILTER_REJECT;e=e.parentElement;}return NodeFilter.FILTER_ACCEPT;}});let n;while((n=tw.nextNode())){const blk=cBlk(n);if(prev&&blk!==prev&&norm.length&&!ws){norm+=' ';map.push(null);ws=true;}prev=blk;const s=n.data;for(let i=0;i<s.length;i++){if(/\\s/.test(s[i])){if(!ws){norm+=' ';map.push([n,i]);ws=true;}}else{norm+=s[i];map.push([n,i]);ws=false;}}}if(ws&&norm.length){norm=norm.slice(0,-1);map.pop();}return{norm,map};};";

const READ_SELECTION_JS: &str = "(()=>{const a=document.activeElement;if(a&&String(a.type||'').toLowerCase()==='password')return '';const clicked=window.__sageClickedMarkId||null;window.__sageClickedMarkId=null;const sel=window.getSelection?window.getSelection():null;const text=sel?String(sel).trim().slice(0,4000):'';let occurrence=0;if(text&&sel&&sel.rangeCount>0&&document.body){const range=sel.getRangeAt(0);__WALK__ const{norm,map}=walk(document.body);const needle=text.replace(/\\s+/g,' ');let start=-1;for(let i=0;i<map.length;i++){const m=map[i];if(!m)continue;try{if(range.comparePoint(m[0],m[1])>=0){start=i;break;}}catch(_){}}let pos=0;while(start>0&&(pos=norm.indexOf(needle,pos))!==-1&&pos<start){occurrence++;pos+=needle.length;}}return JSON.stringify({text,occurrence,clicked_mark_id:clicked});})()";

const SYNC_MARKS_BODY_JS: &str = "(()=>{if(!document.body)return 0;const marks=__MARKS_JSON__;document.querySelectorAll('mark[data-sage-mark-id]').forEach((m)=>{const p=m.parentNode;if(!p)return;while(m.firstChild)p.insertBefore(m.firstChild,m);p.removeChild(m);p.normalize();});const tipOld=document.getElementById('sage-mark-tooltip');if(tipOld)tipOld.style.display='none';const mapById=new Map();for(const m of marks)mapById.set(m.id,m);window.__sageMarksMap=mapById;if(!window.__sageMarksBound){window.__sageMarksBound=true;window.__sageDownPt=null;window.__sageClickedMarkId=null;const clearHover=()=>{document.querySelectorAll('mark[data-sage-hover=\"1\"]').forEach((el)=>el.removeAttribute('data-sage-hover'));const t=document.getElementById('sage-mark-tooltip');if(t)t.style.display='none';};const ensureTip=()=>{let t=document.getElementById('sage-mark-tooltip');if(!t){t=document.createElement('div');t.id='sage-mark-tooltip';t.setAttribute('data-sage-internal','1');const b=document.createElement('div');const m=document.createElement('div');m.className='sage-mt-meta';t.appendChild(b);t.appendChild(m);document.body.appendChild(t);}return t;};document.addEventListener('mouseover',(e)=>{const mk=e.target&&e.target.closest?e.target.closest('mark[data-sage-mark-id]'):null;if(!mk)return;const id=mk.getAttribute('data-sage-mark-id');const info=window.__sageMarksMap&&window.__sageMarksMap.get(id);if(!info)return;clearHover();document.querySelectorAll('mark[data-sage-mark-id]').forEach((el)=>{if(el.getAttribute('data-sage-mark-id')===id)el.setAttribute('data-sage-hover','1');});const tip=ensureTip();tip.firstChild.textContent=info.comment;tip.lastChild.textContent=info.meta+' · Click to edit or resolve';tip.style.display='block';const r=mk.getBoundingClientRect();const tw=tip.offsetWidth||220,th=tip.offsetHeight||48;const left=Math.max(8,Math.min(r.left,window.innerWidth-tw-8));const top=r.top-th-6>=8?r.top-th-6:Math.min(r.bottom+6,window.innerHeight-th-8);tip.style.left=left+'px';tip.style.top=Math.max(8,top)+'px';},true);document.addEventListener('mouseout',(e)=>{const mk=e.target&&e.target.closest?e.target.closest('mark[data-sage-mark-id]'):null;if(!mk)return;const rel=e.relatedTarget&&e.relatedTarget.closest?e.relatedTarget.closest('mark[data-sage-mark-id]'):null;if(!rel||rel.getAttribute('data-sage-mark-id')!==mk.getAttribute('data-sage-mark-id'))clearHover();},true);document.addEventListener('scroll',clearHover,true);document.addEventListener('mousedown',(e)=>{window.__sageDownPt=[e.clientX,e.clientY];clearHover();},true);document.addEventListener('click',(e)=>{const mk=e.target&&e.target.closest?e.target.closest('mark[data-sage-mark-id]'):null;const pt=window.__sageDownPt;const moved=pt?Math.hypot(e.clientX-pt[0],e.clientY-pt[1]):0;window.__sageClickedMarkId=(mk&&moved<6)?mk.getAttribute('data-sage-mark-id'):null;},true);}if(!marks.length){try{const s=window.getSelection&&window.getSelection();if(s)s.removeAllRanges();}catch(_){}return 0;}__WALK__ const{norm,map}=walk(document.body);const claimed=[];const slices=[];for(const mk of marks){const needle=String(mk.quote||'').trim().replace(/\\s+/g,' ');if(!needle)continue;let found=-1,pos=0,seen=0;while((pos=norm.indexOf(needle,pos))!==-1){if(seen===(mk.occurrence||0)){found=pos;break;}seen++;pos+=needle.length;}if(found<0)continue;const end=found+needle.length;if(claimed.some(([s,e])=>!(end<=s||found>=e)))continue;claimed.push([found,end]);let curNode=null,segStart=0,segEnd=0,segOrd=0;const flush=()=>{if(curNode)slices.push({node:curNode,start:segStart,end:segEnd,id:mk.id,ord:segOrd});};for(let i=found;i<end;i++){const entry=map[i];if(!entry)continue;if(entry[0]===curNode){segEnd=entry[1]+1;}else{flush();curNode=entry[0];segStart=entry[1];segEnd=entry[1]+1;segOrd=i;}}flush();}slices.sort((a,b)=>a.ord-b.ord);for(let i=slices.length-1;i>=0;i--){const sl=slices[i];if(!sl.node.parentNode||sl.start>=sl.node.data.length)continue;const end=Math.min(sl.end,sl.node.data.length);if(end<=sl.start)continue;if(end<sl.node.data.length)sl.node.splitText(end);const target=sl.start>0?sl.node.splitText(sl.start):sl.node;const el=document.createElement('mark');el.setAttribute('data-sage-mark-id',sl.id);target.parentNode.insertBefore(el,target);el.appendChild(target);}try{const s=window.getSelection&&window.getSelection();if(s)s.removeAllRanges();}catch(_){}return claimed.length;})()";

#[derive(Clone, Debug, PartialEq)]
pub struct SandboxSelection {
    pub text: String,
    pub anchor: Point<Pixels>,
    pub occurrence: usize,
    pub clicked_mark_id: Option<String>,
}

pub type SandboxSelectionHandler = Rc<dyn Fn(Option<SandboxSelection>, &mut App)>;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ParsedSandboxSelection {
    pub text: String,
    pub occurrence: usize,
    pub clicked_mark_id: Option<String>,
}

pub fn clamp_sandbox_selection(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .take(MAX_SANDBOX_SELECTION_CHARS)
        .collect()
}

pub fn encode_sandbox_marks_json(marks: &[SandboxAnnotationMark]) -> String {
    let arr: Vec<Value> = marks
        .iter()
        .take(MAX_SANDBOX_MARKS)
        .map(|m| json!({"id": m.id, "quote": m.quote, "comment": m.comment, "meta": m.meta, "occurrence": m.occurrence}))
        .collect();
    Value::Array(arr)
        .to_string()
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

pub fn build_sandbox_marks_sync_js(marks: &[SandboxAnnotationMark]) -> String {
    SYNC_MARKS_BODY_JS
        .replace("__MARKS_JSON__", &encode_sandbox_marks_json(marks))
        .replace("__WALK__", WALK_TEXT_JS)
}

pub fn parse_sandbox_selection_payload(raw: &str) -> ParsedSandboxSelection {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ParsedSandboxSelection::default();
    }
    let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(trimmed) else {
        return ParsedSandboxSelection {
            text: clamp_sandbox_selection(trimmed),
            ..Default::default()
        };
    };
    ParsedSandboxSelection {
        text: clamp_sandbox_selection(obj.get("text").and_then(Value::as_str).unwrap_or("")),
        occurrence: obj.get("occurrence").and_then(Value::as_u64).unwrap_or(0) as usize,
        clicked_mark_id: obj
            .get("clicked_mark_id")
            .and_then(Value::as_str)
            .map(|id| id.trim().chars().take(128).collect::<String>())
            .filter(|id| !id.is_empty()),
    }
}

impl ChromiumSession {
    pub(super) fn read_sandbox_selection(&mut self) -> Result<String, CdpError> {
        if self.sandbox.is_none() {
            return Ok(String::new());
        }
        let js = READ_SELECTION_JS.replace("__WALK__", WALK_TEXT_JS);
        Ok(self
            .eval_isolated_or_main(&js)?
            .as_str()
            .unwrap_or_default()
            .to_owned())
    }

    pub(super) fn sync_sandbox_marks(
        &mut self,
        marks: &[SandboxAnnotationMark],
    ) -> Result<Option<FrameSnapshot>, CdpError> {
        if self.sandbox.is_none() {
            return Ok(None);
        }
        let _ = self.eval_isolated_or_main(&build_sandbox_marks_sync_js(marks))?;
        self.capture_frame().map(Some)
    }
}

impl BrowserPane {
    pub(super) fn dispatch_hover(&mut self, pos: Option<(f64, f64)>) {
        let blocked =
            self.comment_mode || self.pointer_selecting || self.menu_open || self.autofill_open;
        let elapsed = pos.and_then(|_| self.last_pointer_move.map(|t| t.elapsed().as_millis()));
        if !should_forward_hover_move(
            self.visible,
            self.frozen,
            self.worker.is_some(),
            blocked,
            elapsed,
        ) {
            return;
        }
        let (x, y) = pos.unwrap_or((-1.0, -1.0));
        self.last_pointer_move = pos.map(|_| std::time::Instant::now());
        self.send_worker(WorkerCommand::Pointer {
            kind: "mouseMoved",
            x,
            y,
            click_count: 0,
            capture: false,
        });
    }
    pub fn set_sandbox_selection_handler(&mut self, handler: SandboxSelectionHandler) {
        if self.mode.is_artifact_sandbox() {
            self.sandbox_selection = Some(handler);
        }
    }

    pub fn sync_sandbox_marks(&mut self, marks: Vec<SandboxAnnotationMark>) {
        if self.mode.is_artifact_sandbox() {
            self.send_worker(WorkerCommand::SyncSandboxMarks(marks));
        }
    }

    pub(super) fn request_sandbox_selection(&mut self, intent: SelectionIntent) {
        if self.mode.is_artifact_sandbox() {
            self.send_worker(WorkerCommand::ReadSelection(intent));
        }
    }

    pub(super) fn intercept_sandbox_copy(&mut self, ev: &KeyDownEvent) -> bool {
        let m = &ev.keystroke.modifiers;
        let primary = if cfg!(target_os = "macos") {
            m.platform && !m.control
        } else {
            m.control && !m.platform
        };
        let copy = primary && !m.alt && !m.shift && ev.keystroke.key.eq_ignore_ascii_case("c");
        if copy && self.mode.is_artifact_sandbox() {
            self.request_sandbox_selection(SelectionIntent::Copy);
        }
        copy && self.mode.is_artifact_sandbox()
    }

    pub(super) fn apply_sandbox_selection(
        &mut self,
        intent: SelectionIntent,
        raw: String,
        cx: &mut Context<Self>,
    ) {
        let parsed = parse_sandbox_selection_payload(&raw);
        match intent {
            SelectionIntent::Copy if !parsed.text.is_empty() => {
                copy_and_toast(&self.state, parsed.text, "Copied selection.", cx);
            }
            SelectionIntent::Copy => {}
            SelectionIntent::Annotate(anchor) => {
                if let Some(handler) = self.sandbox_selection.clone() {
                    let sel = (!parsed.text.is_empty() || parsed.clicked_mark_id.is_some())
                        .then_some(SandboxSelection {
                            text: parsed.text,
                            anchor,
                            occurrence: parsed.occurrence,
                            clicked_mark_id: parsed.clicked_mark_id,
                        });
                    handler(sel, cx);
                }
            }
        }
    }
}
