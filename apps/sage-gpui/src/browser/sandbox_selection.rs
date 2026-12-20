//! Artifact-sandbox-only text selection & persistent annotation mark bridge (`PR-06c`, `VQ1`).

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{App, Context, KeyDownEvent, Pixels, Point};
use serde_json::{Value, json};

use super::BrowserPane;
use super::chromium::{CdpError, ChromiumSession, FrameSnapshot};
pub use super::viewport_hygiene::SandboxAnnotationMark;
use super::viewport_hygiene::{HOVER_MOVE_INTERVAL_MS, HoverMoveDecision, decide_hover_move};
use super::warm_start::{SelectionIntent, WorkerCommand};
use crate::ui::copy_and_toast;

/// Longest selection (in chars) the bridge forwards to the clipboard or an annotation quote.
pub const MAX_SANDBOX_SELECTION_CHARS: usize = 4000;
/// Maximum persisted annotation marks synced into one sandboxed HTML document.
pub const MAX_SANDBOX_MARKS: usize = 64;

const WALK_TEXT_JS: &str = "const MAX_CH=262144;const BLK=/^(P|DIV|LI|TR|TD|TH|H[1-6]|BLOCKQUOTE|PRE|SECTION|ARTICLE|HEADER|FOOTER|MAIN|ASIDE|DT|DD|FIGCAPTION|CAPTION|BODY)$/;const SKIP=/^(SCRIPT|STYLE|NOSCRIPT|TEMPLATE|TEXTAREA|TITLE)$/;const cBlk=(n)=>{let e=n.parentElement;while(e&&!BLK.test(e.tagName))e=e.parentElement;return e||document.body;};const walk=(root)=>{let norm='',prev=null,ws=true,sc=0;const runs=[];const tw=document.createTreeWalker(root,NodeFilter.SHOW_ELEMENT|NodeFilter.SHOW_TEXT,{acceptNode(n){if(n.nodeType===1){if(SKIP.test(n.tagName)||n.getAttribute('data-sage-internal')==='1'||n.hidden)return NodeFilter.FILTER_REJECT;if(getComputedStyle(n).display==='none')return NodeFilter.FILTER_REJECT;return n.tagName==='BR'?NodeFilter.FILTER_ACCEPT:NodeFilter.FILTER_SKIP;}const p=n.parentElement;if(p){const v=getComputedStyle(p).visibility;if(v==='hidden'||v==='collapse')return NodeFilter.FILTER_REJECT;}return NodeFilter.FILTER_ACCEPT;}});let n;while((n=tw.nextNode())){if(n.nodeType===1){if(norm.length&&!ws){norm+=' ';ws=true;}continue;}if(sc>=MAX_CH)break;const blk=cBlk(n);if(prev&&blk!==prev&&norm.length&&!ws){norm+=' ';ws=true;}prev=blk;const s=n.data,leadWs=ws,ns=norm.length,lim=Math.min(s.length,MAX_CH-sc);sc+=lim;for(let i=0;i<lim;i++){if(/\\s/.test(s[i])){if(!ws){norm+=' ';ws=true;}}else{norm+=s[i];ws=false;}}if(norm.length>ns)runs.push({n,ns,ne:norm.length,leadWs});}if(ws&&norm.length){norm=norm.slice(0,-1);if(runs.length&&runs[runs.length-1].ne>norm.length){runs[runs.length-1].ne=norm.length;if(runs[runs.length-1].ne<=runs[runs.length-1].ns)runs.pop();}}return{norm,runs};};const rawToNorm=(r,off)=>{let ws=r.leadWs,k=r.ns;const s=r.n.data,lim=Math.min(off,s.length);for(let i=0;i<lim;i++){if(/\\s/.test(s[i])){if(!ws){k++;ws=true;}}else{k++;ws=false;}}return Math.min(k,r.ne);};const normToRaw=(r,ts,te)=>{let ws=r.leadWs,k=r.ns,rs=-1,re=-1;const s=r.n.data;for(let i=0;i<s.length;i++){const isW=/\\s/.test(s[i]);if(isW&&ws)continue;if(k===ts&&rs<0)rs=i;if(k===te-1){re=i+1;break;}k++;ws=isW;}return[rs,re];};";

const READ_SELECTION_JS: &str = "(()=>{const a=document.activeElement;if(a&&String(a.type||'').toLowerCase()==='password')return '';const clicked=window.__sageClickedMarkId||null;window.__sageClickedMarkId=null;const sel=window.getSelection?window.getSelection():null;let text=sel?String(sel).trim().slice(0,4000):'';let occurrence=0;if(sel&&!sel.isCollapsed&&sel.rangeCount>0&&document.body){const range=sel.getRangeAt(0);__WALK__ const{norm,runs}=walk(document.body);let s0=-1,s1=-1;for(const r of runs){let c0,c1;try{c0=range.comparePoint(r.n,0);c1=range.comparePoint(r.n,r.n.data.length);}catch(_){continue;}if(c1<0)continue;if(c0>0)break;const a0=range.startContainer===r.n?rawToNorm(r,range.startOffset):r.ns;const b0=range.endContainer===r.n?rawToNorm(r,range.endOffset):r.ne;if(b0>a0){if(s0<0)s0=a0;s1=b0;}}if(s0>=0&&s1>s0){const q=norm.slice(s0,s1).trim().slice(0,4000);if(q){text=q;let pos=0;while((pos=norm.indexOf(q,pos))!==-1&&pos<s0){occurrence++;pos+=q.length;}}}}return JSON.stringify({text,occurrence,clicked_mark_id:clicked});})()";

const SYNC_MARKS_BODY_JS: &str = "(()=>{if(!document.body)return 0;__WALK__ const marks=__MARKS_JSON__;const mapById=new Map();for(const m of marks)mapById.set(m.id,m);window.__sageMarksMap=mapById;window.__sageMarksList=marks;window.__sageObsCount=0;const applyMarks=(clearSel)=>{if(window.__sageMutating||!document.body)return 0;window.__sageMutating=true;try{document.querySelectorAll('mark[data-sage-mark-id]').forEach((m)=>{const p=m.parentNode;if(!p)return;while(m.firstChild)p.insertBefore(m.firstChild,m);p.removeChild(m);p.normalize();});const tipOld=document.getElementById('sage-mark-tooltip');if(tipOld)tipOld.style.display='none';const list=window.__sageMarksList||[];if(!list.length){if(clearSel){try{const s=window.getSelection&&window.getSelection();if(s)s.removeAllRanges();}catch(_){}}return 0;}const{norm,runs}=walk(document.body);const claimed=[];const slices=[];for(const mk of list){const needle=String(mk.quote||'').trim().replace(/\\s+/g,' ');if(!needle)continue;let found=-1,pos=0,seen=0;while((pos=norm.indexOf(needle,pos))!==-1){if(seen===(mk.occurrence||0)){found=pos;break;}seen++;pos+=needle.length;}if(found<0)continue;const end=found+needle.length;if(claimed.some(([s,e])=>!(end<=s||found>=e)))continue;claimed.push([found,end]);for(const r of runs){if(r.ne<=found)continue;if(r.ns>=end)break;const ts=Math.max(found,r.ns),te=Math.min(end,r.ne);const[rs,re]=normToRaw(r,ts,te);if(rs>=0&&re>rs)slices.push({node:r.n,start:rs,end:re,id:mk.id,ord:ts});}}slices.sort((a,b)=>a.ord-b.ord);for(let i=slices.length-1;i>=0;i--){const sl=slices[i];if(!sl.node.parentNode||sl.start>=sl.node.data.length)continue;const end=Math.min(sl.end,sl.node.data.length);if(end<=sl.start)continue;if(end<sl.node.data.length)sl.node.splitText(end);const target=sl.start>0?sl.node.splitText(sl.start):sl.node;const el=document.createElement('mark');el.setAttribute('data-sage-mark-id',sl.id);target.parentNode.insertBefore(el,target);el.appendChild(target);}if(clearSel){try{const s=window.getSelection&&window.getSelection();if(s)s.removeAllRanges();}catch(_){}}return claimed.length;}finally{if(window.__sageObs)window.__sageObs.takeRecords();window.__sageMutating=false;}};window.__sageApplyMarks=applyMarks;if(!window.__sageMarksBound){window.__sageMarksBound=true;window.__sageDownPt=null;window.__sageClickedMarkId=null;const clearHover=()=>{document.querySelectorAll('mark[data-sage-hover=\"1\"]').forEach((el)=>el.removeAttribute('data-sage-hover'));const t=document.getElementById('sage-mark-tooltip');if(t)t.style.display='none';};const ensureTip=()=>{let t=document.getElementById('sage-mark-tooltip');if(!t){t=document.createElement('div');t.id='sage-mark-tooltip';t.setAttribute('data-sage-internal','1');const b=document.createElement('div');const m=document.createElement('div');m.className='sage-mt-meta';t.appendChild(b);t.appendChild(m);document.body.appendChild(t);}return t;};document.addEventListener('mouseover',(e)=>{const mk=e.target&&e.target.closest?e.target.closest('mark[data-sage-mark-id]'):null;if(!mk)return;const id=mk.getAttribute('data-sage-mark-id');const info=window.__sageMarksMap&&window.__sageMarksMap.get(id);if(!info)return;clearHover();document.querySelectorAll('mark[data-sage-mark-id]').forEach((el)=>{if(el.getAttribute('data-sage-mark-id')===id)el.setAttribute('data-sage-hover','1');});const tip=ensureTip();tip.firstChild.textContent=info.comment;tip.lastChild.textContent=info.meta+' · Click to edit or resolve';tip.style.display='block';const r=mk.getBoundingClientRect();const tw=tip.offsetWidth||220,th=tip.offsetHeight||48;const left=Math.max(8,Math.min(r.left,window.innerWidth-tw-8));const top=r.top-th-6>=8?r.top-th-6:Math.min(r.bottom+6,window.innerHeight-th-8);tip.style.left=left+'px';tip.style.top=Math.max(8,top)+'px';},true);document.addEventListener('mouseout',(e)=>{const mk=e.target&&e.target.closest?e.target.closest('mark[data-sage-mark-id]'):null;if(!mk)return;const rel=e.relatedTarget&&e.relatedTarget.closest?e.relatedTarget.closest('mark[data-sage-mark-id]'):null;if(!rel||rel.getAttribute('data-sage-mark-id')!==mk.getAttribute('data-sage-mark-id'))clearHover();},true);document.addEventListener('scroll',clearHover,true);document.addEventListener('mousedown',(e)=>{window.__sageDownPt=[e.clientX,e.clientY];clearHover();},true);document.addEventListener('click',(e)=>{const mk=e.target&&e.target.closest?e.target.closest('mark[data-sage-mark-id]'):null;const pt=window.__sageDownPt;const moved=pt?Math.hypot(e.clientX-pt[0],e.clientY-pt[1]):0;window.__sageClickedMarkId=(mk&&moved<6)?mk.getAttribute('data-sage-mark-id'):null;},true);if(typeof MutationObserver==='function'){window.__sageObs=new MutationObserver((muts)=>{if(window.__sageMutating||!window.__sageMarksList||!window.__sageMarksList.length||window.__sageObsCount>=64)return;const ext=muts.some((m)=>{const t=m.target;const el=t&&t.nodeType===1?t:t&&t.parentElement;return !el||!el.closest||!el.closest('#sage-mark-tooltip');});if(!ext)return;clearTimeout(window.__sageObsTimer);window.__sageObsTimer=setTimeout(()=>{if(window.__sageObsCount<64&&window.__sageApplyMarks){window.__sageObsCount++;window.__sageApplyMarks(false);}},80);});window.__sageObs.observe(document.body,{childList:true,subtree:true,characterData:true});}}return applyMarks(true);})()";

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

pub fn parse_sandbox_selection_payload(raw: &str) -> ParsedSandboxSelection {
    let trimmed = raw.trim();
    let Ok(Value::Object(o)) = serde_json::from_str::<Value>(trimmed) else {
        return ParsedSandboxSelection {
            text: clamp_sandbox_selection(trimmed),
            ..Default::default()
        };
    };
    let s = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or("");
    let mark: String = s("clicked_mark_id").trim().chars().take(128).collect();
    ParsedSandboxSelection {
        text: clamp_sandbox_selection(s("text")),
        occurrence: o.get("occurrence").and_then(Value::as_u64).unwrap_or(0) as usize,
        clicked_mark_id: (!mark.is_empty()).then_some(mark),
    }
}

impl ChromiumSession {
    pub(super) fn read_sandbox_selection(&mut self) -> Result<String, CdpError> {
        if self.sandbox.is_none() {
            return Ok(String::new());
        }
        let js = READ_SELECTION_JS.replace("__WALK__", WALK_TEXT_JS);
        Ok(self
            .eval_in_isolated_world(&js, false)?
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
        let js = SYNC_MARKS_BODY_JS
            .replace("__MARKS_JSON__", &encode_sandbox_marks_json(marks))
            .replace("__WALK__", WALK_TEXT_JS);
        let _ = self.eval_in_isolated_world(&js, false)?;
        self.capture_frame().map(Some)
    }
}

impl BrowserPane {
    fn hover_blocked(&self) -> bool {
        self.comment_mode || self.pointer_selecting || self.menu_open || self.autofill_open
    }

    fn send_hover_point(&mut self, pos: Option<(f64, f64)>) {
        let (x, y) = pos.unwrap_or((-1.0, -1.0));
        self.last_pointer_move = pos.map(|_| Instant::now());
        self.send_worker(WorkerCommand::Pointer {
            kind: "mouseMoved",
            x,
            y,
            click_count: 0,
            capture: false,
        });
    }

    pub(super) fn dispatch_hover(&mut self, pos: Option<(f64, f64)>, cx: &mut Context<Self>) {
        let elapsed = pos.and_then(|_| self.last_pointer_move.map(|t| t.elapsed().as_millis()));
        match decide_hover_move(
            self.visible,
            self.frozen,
            self.worker.is_some(),
            self.hover_blocked(),
            elapsed,
        ) {
            HoverMoveDecision::Ignore => {
                (self.hover_trailing, self.hover_flush_task) = (None, None)
            }
            HoverMoveDecision::SendNow => {
                (self.hover_trailing, self.hover_flush_task) = (None, None);
                self.send_hover_point(pos);
            }
            HoverMoveDecision::DeferTrailing => {
                self.hover_trailing = pos;
                if self.hover_flush_task.is_some() {
                    return;
                }
                let wait = HOVER_MOVE_INTERVAL_MS
                    .saturating_sub(elapsed.unwrap_or(0))
                    .max(1) as u64;
                self.hover_flush_task = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(wait))
                        .await;
                    let _ = this.update(cx, |p, _| {
                        p.hover_flush_task = None;
                        if let Some(pt) = p.hover_trailing.take()
                            && p.visible
                            && !p.frozen
                            && p.worker.is_some()
                            && !p.hover_blocked()
                        {
                            p.send_hover_point(Some(pt));
                        }
                    });
                }));
            }
        }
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
        let p = parse_sandbox_selection_payload(&raw);
        match intent {
            SelectionIntent::Copy if !p.text.is_empty() => {
                copy_and_toast(&self.state, p.text, "Copied selection.", cx)
            }
            SelectionIntent::Copy => {}
            SelectionIntent::Annotate(anchor) => {
                if let Some(handler) = self.sandbox_selection.clone() {
                    let sel = (!p.text.is_empty() || p.clicked_mark_id.is_some()).then_some(
                        SandboxSelection {
                            text: p.text,
                            anchor,
                            occurrence: p.occurrence,
                            clicked_mark_id: p.clicked_mark_id,
                        },
                    );
                    handler(sel, cx);
                }
            }
        }
    }
}
