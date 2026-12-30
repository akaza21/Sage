pub const SANDBOX_LIB_PREFIX: &str = "/_sage/lib/";
pub const PREACT_HTM_ASSET: &str = "preact-htm.min.js";
pub const CHARTS_ASSET: &str = "sage-charts.min.js";
pub const UI_CSS_ASSET: &str = "sage-ui.css";

pub const SANDBOX_LIB_FILES: &[&str] = &[PREACT_HTM_ASSET, CHARTS_ASSET, UI_CSS_ASSET];

pub struct RuntimeAsset {
    pub name: &'static str,
    pub path: &'static str,
    pub content_type: &'static str,
    pub body: &'static [u8],
}

const PREACT_HTM_JS: &str = r#"(function(g){'use strict';
const F=Symbol('Fragment');
const SVG_NS='http://www.w3.org/2000/svg';
let cur=null,rootRef=null,hIdx=0,pendFx=[],liveSlots=null;
const h=(t,p,...c)=>({t,p:p||{},c:c.flat(4).filter(x=>x!=null&&x!==false&&x!==true)});
const norm=(s)=>String(s).replace(/&/g,'&amp;').replace(/</g,'&lt;');
const setRef=(ref,val)=>{
  if(!ref)return;
  if(typeof ref==='function'){ref(val);}
  else if(typeof ref==='object'&&'current'in ref){ref.current=val;}
};
const applyProp=(el,k,v,prev,isSvg)=>{
  if(k==='key'||k==='children')return;
  if(k==='ref'){if(prev!==v){if(prev)setRef(prev,null);if(v)setRef(v,el);}return;}
  if(/^on[A-Z]|^on[a-z]/.test(k)&&(typeof v==='function'||typeof prev==='function')){
    const ev=k.slice(2).toLowerCase();
    const map=el.__sageE||(el.__sageE={});
    if(map[ev]&&!v){el.removeEventListener(ev,map[ev].wrap);delete map[ev];return;}
    if(!map[ev]){
      const rec={fn:v,wrap:(e)=>rec.fn&&rec.fn(e)};
      map[ev]=rec;
      el.addEventListener(ev,rec.wrap);
    }else{map[ev].fn=v;}
    return;
  }
  if(k==='style'){
    if(v&&typeof v==='object'){
      if(prev&&typeof prev==='object'){for(const sk in prev){if(!(sk in v))el.style[sk]='';}}
      Object.assign(el.style,v);
    }else if(typeof v==='string'){el.setAttribute('style',v);}
    else if(prev){el.removeAttribute('style');}
    return;
  }
  if(k==='className'||k==='class'){
    const cls=v==null||v===false?'':String(v);
    if(isSvg)el.setAttribute('class',cls);else el.className=cls;
    return;
  }
  if(k==='value'&&!isSvg&&('value'in el)&&el.tagName!=='BUTTON'){
    const next=v==null?'':String(v);
    if(el.value!==next)el.value=next;
    return;
  }
  if(k==='checked'&&!isSvg&&('checked'in el)){el.checked=Boolean(v);return;}
  if(v===false||v==null){el.removeAttribute(k);if(!isSvg&&k in el&&k!=='list'&&k!=='form'&&k!=='type'){try{el[k]='';}catch(_){}}return;}
  if(v===true){el.setAttribute(k,'');if(!isSvg&&k in el&&typeof el[k]==='boolean'){try{el[k]=true;}catch(_){}}return;}
  if(!isSvg&&k in el&&k!=='list'&&k!=='form'&&k!=='type'){try{el[k]=v;return;}catch(_){}}
  el.setAttribute(k,String(v));
};
const syncProps=(el,next,prev,isSvg)=>{
  for(const k in prev){if(!(k in next))applyProp(el,k,undefined,prev[k],isSvg);}
  for(const k in next){if(k==='ref'||next[k]!==prev[k])applyProp(el,k,next[k],prev[k],isSvg);}
};
const unmountTree=(node)=>{
  if(!node||typeof node!=='object')return;
  if(node.t==='text'||node.nodeType===3)return;
  if(node.__sageRef)setRef(node.__sageRef,null);
  if(node.childNodes){for(let i=0;i<node.childNodes.length;i++)unmountTree(node.childNodes[i]);}
};
const renderComp=(vnode,slot)=>{
  let st=rootRef._map.get(slot);
  if(!st){st={hooks:[],fx:[]};rootRef._map.set(slot,st);}
  liveSlots.add(slot);
  const prevC=cur,prevI=hIdx;
  cur=st;hIdx=0;
  let out;
  try{out=vnode.t({...vnode.p,children:vnode.c});}
  finally{cur=prevC;hIdx=prevI;}
  if(st.fx.length){
    const list=st.fx.splice(0);
    pendFx.push(()=>list.forEach(run=>run()));
  }
  return out;
};
const flattenChildren=(v,out)=>{
  if(v==null||typeof v==='boolean')return;
  if(Array.isArray(v)){for(let i=0;i<v.length;i++)flattenChildren(v[i],out);return;}
  if(typeof v==='object'&&v.t===F){for(let i=0;i<v.c.length;i++)flattenChildren(v.c[i],out);return;}
  out.push(v);
};
const resolveVnode=(v,path)=>{
  let node=v,guard=0;
  while(node&&typeof node==='object'&&typeof node.t==='function'&&guard++<32){
    const slot=path+':'+(node.p&&node.p.key!=null?'k'+node.p.key:(node.t.name||'c'));
    node=renderComp(node,slot);
  }
  return node;
};
const makeDom=(v,isSvg,path)=>{
  const n=resolveVnode(v,path);
  if(n==null||typeof n==='boolean')return document.createTextNode('');
  if(typeof n==='string'||typeof n==='number')return document.createTextNode(String(n));
  if(Array.isArray(n)||n.t===F){
    const f=document.createDocumentFragment();
    const list=[];flattenChildren(n,list);
    for(let i=0;i<list.length;i++)f.appendChild(makeDom(list[i],isSvg,path+'.'+i));
    return f;
  }
  const svg=isSvg||n.t==='svg';
  const el=svg?document.createElementNS(SVG_NS,n.t):document.createElement(n.t);
  el.__sageTag=n.t;
  el.__sageProps={};
  if(n.p&&n.p.ref)el.__sageRef=n.p.ref;
  if(n.p&&n.p.key!=null)el.__sageKey=String(n.p.key);
  syncProps(el,n.p||{},el.__sageProps,svg);
  el.__sageProps={...(n.p||{})};
  const list=[];flattenChildren(n.c,list);
  for(let i=0;i<list.length;i++)el.appendChild(makeDom(list[i],svg,path+'.'+i));
  return el;
};
const patchChild=(parent,oldNode,v,isSvg,path)=>{
  const n=resolveVnode(v,path);
  if(n==null||typeof n==='boolean'){
    const empty=document.createTextNode('');
    if(oldNode){
      if(oldNode.nodeType===3){if(oldNode.data!=='')oldNode.data='';return oldNode;}
      unmountTree(oldNode);parent.replaceChild(empty,oldNode);
    }else{parent.appendChild(empty);}
    return empty;
  }
  if(typeof n==='string'||typeof n==='number'){
    const txt=String(n);
    if(oldNode&&oldNode.nodeType===3){if(oldNode.data!==txt)oldNode.data=txt;return oldNode;}
    const t=document.createTextNode(txt);
    if(oldNode){unmountTree(oldNode);parent.replaceChild(t,oldNode);}else{parent.appendChild(t);}
    return t;
  }
  const svg=isSvg||n.t==='svg';
  const nKey=n.p&&n.p.key!=null?String(n.p.key):undefined;
  if(oldNode&&oldNode.nodeType===1&&oldNode.__sageTag===n.t&&oldNode.__sageKey===nKey){
    const nextProps=n.p||{};
    oldNode.__sageRef=nextProps.ref||null;
    syncProps(oldNode,nextProps,oldNode.__sageProps||{},svg);
    oldNode.__sageProps={...nextProps};
    const nextList=[];flattenChildren(n.c,nextList);
    patchList(oldNode,nextList,svg,path);
    return oldNode;
  }
  const fresh=makeDom(n,svg,path);
  if(oldNode){unmountTree(oldNode);parent.replaceChild(fresh,oldNode);}else{parent.appendChild(fresh);}
  return fresh;
};
const patchList=(parent,list,isSvg,path)=>{
  const existing=Array.from(parent.childNodes);
  for(let i=0;i<list.length;i++){
    const item=list[i];
    const old=existing[i]||null;
    patchChild(parent,old,item,isSvg,path+'.'+i);
  }
  while(parent.childNodes.length>list.length){
    const tail=parent.lastChild;
    unmountTree(tail);
    parent.removeChild(tail);
  }
};
const roots=new WeakMap();
const getRoot=(el)=>{let r=roots.get(el);if(!r){r={_map:new Map(),el};roots.set(el,r);}return r;};
const flush=(r)=>{
  const prevR=rootRef,prevC=cur,prevSlots=liveSlots;
  rootRef=r;cur=null;pendFx=[];liveSlots=new Set();
  try{
    const list=[];
    flattenChildren(r.node,list);
    patchList(r.el,list,false,'r');
    for(const [slot,st] of r._map){
      if(!liveSlots.has(slot)){
        if(st.hooks){for(const hk of st.hooks){if(hk&&typeof hk.c==='function'){try{hk.c();}catch(_){}hk.c=null;}}}
        r._map.delete(slot);
      }
    }
  }finally{
    rootRef=prevR;cur=prevC;liveSlots=prevSlots;
  }
  const q=pendFx.splice(0);
  for(let i=0;i<q.length;i++){try{q[i]();}catch(_){}}
};
const sched=(r)=>{if(r._q)return;r._q=1;queueMicrotask(()=>{r._q=0;flush(r);});};
const render=(vnode,container)=>{
  if(!container)return;
  const r=getRoot(container);
  r.node=vnode;
  flush(r);
};
const useHook=(init)=>{
  const st=cur,rr=rootRef;const i=hIdx++;
  if(!st||!rr)throw new Error('hook outside render');
  if(i>=st.hooks.length)st.hooks[i]=init();
  return [rr,st,i];
};
const useState=(init)=>{
  const [rr,st,i]=useHook(()=>({v:typeof init==='function'?init():init}));
  const set=(nv)=>{const next=typeof nv==='function'?nv(st.hooks[i].v):nv;if(!Object.is(next,st.hooks[i].v)){st.hooks[i].v=next;sched(rr);}};
  return [st.hooks[i].v,set];
};
const useRef=(init)=>{const [,st,i]=useHook(()=>({current:init}));return st.hooks[i];};
const sameDeps=(a,b)=>a&&b&&a.length===b.length&&a.every((x,i)=>Object.is(x,b[i]));
const useMemo=(fn,deps)=>{
  const [,st,i]=useHook(()=>({v:null,d:null}));
  if(!st.hooks[i].d||!sameDeps(st.hooks[i].d,deps)){st.hooks[i].v=fn();st.hooks[i].d=deps;}
  return st.hooks[i].v;
};
const useCallback=(fn,deps)=>useMemo(()=>fn,deps);
const useEffect=(fn,deps)=>{
  const [,st,i]=useHook(()=>({d:null,c:null}));
  if(!deps||!sameDeps(st.hooks[i].d,deps)){
    st.hooks[i].d=deps;
    const run=()=>{if(typeof st.hooks[i].c==='function'){try{st.hooks[i].c();}catch(_){}st.hooks[i].c=null;}st.hooks[i].c=fn();};
    st.fx.push(run);
  }
};
const parseHtml=(strings,...vals)=>{
  const ph=(i)=>`\u0000${i}\u0000`;
  let s='';
  for(let i=0;i<strings.length;i++){s+=strings[i];if(i<vals.length)s+=ph(i);}
  let p=0;
  const skip=()=>{while(p<s.length&&/\s/.test(s[p]))p++;};
  const decode=(tok)=>{
    const m=/^\u0000(\d+)\u0000$/.exec(tok);
    if(m)return vals[Number(m[1])];
    return tok.replace(/\u0000(\d+)\u0000/g,(_,i)=>String(vals[Number(i)]??''));
  };
  const readWord=()=>{const st=p;while(p<s.length&&!/[\s>=]/.test(s[p]))p++;return s.slice(st,p);};
  const readTagName=()=>{const st=p;while(p<s.length&&!/[\s>/]/.test(s[p]))p++;return s.slice(st,p);};
  const readAttrVal=()=>{
    skip();
    if(s[p]!=='=')return true;
    p++;skip();
    if(s[p]==='"'||s[p]==="'"){
      const q=s[p++];const st=p;
      while(p<s.length&&s[p]!==q)p++;
      const out=s.slice(st,p);if(p<s.length)p++;return decode(out);
    }
    const st=p;
    while(p<s.length&&!/[\s>]/.test(s[p]))p++;
    if(p>st&&s[p-1]==='/'&&s[p]==='>'){p--;return decode(s.slice(st,p));}
    return decode(s.slice(st,p));
  };
  const parseNodes=(stop)=>{
    const out=[];
    while(p<s.length){
      if(s[p]==='<'){
        if(s[p+1]==='/'){
          p+=2;readTagName();while(p<s.length&&s[p]!=='>')p++;if(p<s.length)p++;
          if(stop)return out;continue;
        }
        if(s.slice(p,p+4)==='<!--'){const e=s.indexOf('-->',p+4);p=e<0?s.length:e+3;continue;}
        p++;
        const tagRaw=readTagName();
        const tag=decode(tagRaw);
        const props={};
        skip();
        while(p<s.length&&s[p]!=='>'&&!(s[p]==='/'&&s[p+1]==='>')){
          const before=p;
          if(s.slice(p,p+3)==='...'){
            p+=3;const sp=readWord();const obj=decode(sp);
            if(obj&&typeof obj==='object')Object.assign(props,obj);
          }else{
            const k=readWord();
            if(k){props[k]=readAttrVal();}
          }
          if(p===before)p++;
          skip();
        }
        const selfClose=s[p]==='/'&&s[p+1]==='>';
        while(p<s.length&&s[p]!=='>')p++;
        if(p<s.length)p++;
        const voidTag=typeof tag==='string'&&/^(area|base|br|col|embed|hr|img|input|link|meta|source|track|wbr)$/.test(tag);
        const ch=(selfClose||voidTag)?[]:parseNodes(tag);
        out.push(h(tag==='Fragment'||tag===''?F:tag,props,...ch));
      }else{
        const st=p;while(p<s.length&&s[p]!=='<')p++;
        const chunk=s.slice(st,p);
        let lp=0;const re=/\u0000(\d+)\u0000/g;let m;
        while((m=re.exec(chunk))){
          if(m.index>lp){const tx=chunk.slice(lp,m.index);if(tx.trim())out.push(tx);}
          const v=vals[Number(m[1])];
          if(v!=null&&v!==false&&v!==true)out.push(v);
          lp=m.index+m[0].length;
        }
        if(lp<chunk.length){const tx=chunk.slice(lp);if(tx.trim())out.push(tx);}
      }
    }
    return out;
  };
  const nodes=parseNodes(null);
  return nodes.length===1?nodes[0]:h(F,null,...nodes);
};
const api={h,render,Fragment:F,useState,useEffect,useMemo,useRef,useCallback,html:parseHtml,escapeHtml:norm};
g.sageLib=api;
Object.assign(g,{h,render,Fragment:F,useState,useEffect,useMemo,useRef,useCallback,html:parseHtml});
})(window);"#;

const SAGE_CHARTS_JS: &str = r#"(function(g){'use strict';
const cssVar=(n,fb)=>(getComputedStyle(document.documentElement).getPropertyValue(n)||'').trim()||fb;
const colors=()=>[1,2,3,4,5,6].map(i=>cssVar('--sage-chart-'+i,'#4b8ce6'));
const fg=()=>cssVar('--sage-fg','#ececed');
const muted=()=>cssVar('--sage-muted','#84848a');
const border=()=>cssVar('--sage-border','#222223');
const surface=()=>cssVar('--sage-surface','#1a1a1b');
const fmt=(v)=>{const n=Number(v);if(!Number.isFinite(n))return String(v);if(Math.abs(n)>=1e6)return(n/1e6).toFixed(1)+'M';if(Math.abs(n)>=1e3)return(n/1e3).toFixed(1)+'K';return Number.isInteger(n)?String(n):n.toFixed(1);};
const setup=(el,h)=>{
  const target=typeof el==='string'?document.querySelector(el):el;
  if(!target)return null;
  const w=Math.max(180,Math.floor(target.clientWidth||480));
  const ht=Math.max(140,Math.floor(h||target.clientHeight||220));
  const dpr=Math.min(window.devicePixelRatio||1,2);
  let cv=target.querySelector('canvas[data-sage-chart]');
  if(!cv){cv=document.createElement('canvas');cv.setAttribute('data-sage-chart','1');target.innerHTML='';target.appendChild(cv);}
  cv.style.width=w+'px';cv.style.height=ht+'px';
  cv.width=Math.round(w*dpr);cv.height=Math.round(ht*dpr);
  const ctx=cv.getContext('2d');ctx.setTransform(dpr,0,0,dpr,0,0);ctx.clearRect(0,0,w,ht);
  return {ctx,w,h:ht,cv};
};
const seriesOf=(data)=>{
  if(Array.isArray(data.series)&&data.series.length)return data.series;
  return [{name:data.label||'Value',values:Array.isArray(data.values)?data.values:[]}];
};
const drawAxes=(ctx,pad,w,h,min,max,labels)=>{
  const pw=w-pad.l-pad.r,ph=h-pad.t-pad.b;
  ctx.strokeStyle=border();ctx.lineWidth=1;ctx.fillStyle=muted();ctx.font='11px system-ui,sans-serif';
  for(let i=0;i<=4;i++){
    const y=pad.t+ph*(i/4);
    ctx.beginPath();ctx.moveTo(pad.l,y);ctx.lineTo(w-pad.r,y);ctx.stroke();
    ctx.textAlign='right';ctx.textBaseline='middle';
    ctx.fillText(fmt(max-(max-min)*(i/4)),pad.l-8,y);
  }
  const n=labels.length;
  if(n>0){
    ctx.textAlign='center';ctx.textBaseline='top';
    const step=Math.max(1,Math.ceil(n/8));
    for(let i=0;i<n;i+=step){
      const x=pad.l+pw*(n===1?0.5:i/(n-1));
      ctx.fillText(String(labels[i]).slice(0,12),x,h-pad.b+6);
    }
  }
};
const bar=(el,data={})=>{
  const s=setup(el,data.height);if(!s)return;
  const {ctx,w,h}=s;const pal=colors();
  const labels=data.labels||[];const ser=seriesOf(data);
  const all=ser.flatMap(x=>x.values.map(Number).filter(Number.isFinite));
  const max=Math.max(1,...all,0);const pad={t:16,r:16,b:28,l:48};
  const pw=w-pad.l-pad.r,ph=h-pad.t-pad.b;
  drawAxes(ctx,pad,w,h,0,max,[]);
  const n=Math.max(1,labels.length,ser[0].values.length);
  const gw=pw/n,bw=Math.max(4,(gw*0.72)/ser.length);
  ctx.font='11px system-ui,sans-serif';ctx.textAlign='center';ctx.textBaseline='top';
  for(let i=0;i<n;i++){
    const gx=pad.l+i*gw+gw*0.14;
    ser.forEach((sr,si)=>{
      const v=Math.max(0,Number(sr.values[i]||0));
      const bh=(v/max)*ph;
      ctx.fillStyle=sr.color||pal[si%pal.length];
      const bx=gx+si*bw,by=pad.t+ph-bh;
      ctx.beginPath();if(ctx.roundRect)ctx.roundRect(bx,by,Math.max(2,bw-2),bh,[3,3,0,0]);else ctx.rect(bx,by,Math.max(2,bw-2),bh);ctx.fill();
    });
    if(labels[i]!=null){ctx.fillStyle=muted();ctx.fillText(String(labels[i]).slice(0,10),pad.l+i*gw+gw/2,h-pad.b+6);}
  }
};
const lineOrArea=(el,data={},filled)=>{
  const s=setup(el,data.height);if(!s)return;
  const {ctx,w,h}=s;const pal=colors();
  const labels=data.labels||[];const ser=seriesOf(data);
  const all=ser.flatMap(x=>x.values.map(Number).filter(Number.isFinite));
  const min=Math.min(0,...all),max=Math.max(min+1,...all);
  const pad={t:16,r:16,b:28,l:48};const pw=w-pad.l-pad.r,ph=h-pad.t-pad.b;
  drawAxes(ctx,pad,w,h,min,max,labels);
  ser.forEach((sr,si)=>{
    const vs=sr.values;if(!vs.length)return;
    const col=sr.color||pal[si%pal.length];
    const pts=vs.map((v,i)=>({x:pad.l+pw*(vs.length===1?0.5:i/(vs.length-1)),y:pad.t+ph*(1-(Number(v)-min)/(max-min))}));
    if(filled){
      ctx.save();ctx.beginPath();ctx.moveTo(pts[0].x,pad.t+ph);pts.forEach(p=>ctx.lineTo(p.x,p.y));ctx.lineTo(pts[pts.length-1].x,pad.t+ph);ctx.closePath();
      ctx.globalAlpha=0.18;ctx.fillStyle=col;ctx.fill();ctx.restore();
    }
    ctx.beginPath();ctx.strokeStyle=col;ctx.lineWidth=2;ctx.lineJoin='round';pts.forEach((p,i)=>i?ctx.lineTo(p.x,p.y):ctx.moveTo(p.x,p.y));ctx.stroke();
    ctx.fillStyle=col;pts.forEach(p=>{ctx.beginPath();ctx.arc(p.x,p.y,2.8,0,Math.PI*2);ctx.fill();});
  });
};
const pie=(el,data={})=>{
  const s=setup(el,data.height||220);if(!s)return;
  const {ctx,w,h}=s;const pal=colors();
  const vals=(data.values||[]).map(v=>Math.max(0,Number(v)||0));
  const labels=data.labels||[];const total=vals.reduce((a,b)=>a+b,0)||1;
  const r=Math.min(w*0.28,h*0.42),cx=r+24,cy=h/2;
  let ang=-Math.PI/2;
  vals.forEach((v,i)=>{
    const sl=(v/total)*Math.PI*2;
    ctx.beginPath();ctx.moveTo(cx,cy);ctx.arc(cx,cy,r,ang,ang+sl);ctx.closePath();
    ctx.fillStyle=(data.colors&&data.colors[i])||pal[i%pal.length];ctx.fill();
    ang+=sl;
  });
  if(data.donut){ctx.beginPath();ctx.arc(cx,cy,r*0.58,0,Math.PI*2);ctx.fillStyle=surface();ctx.fill();}
  ctx.font='12px system-ui,sans-serif';ctx.textAlign='left';ctx.textBaseline='middle';
  const lx=cx+r+24;
  vals.forEach((v,i)=>{
    const ly=26+i*20;if(ly>h-10)return;
    ctx.fillStyle=(data.colors&&data.colors[i])||pal[i%pal.length];ctx.fillRect(lx,ly-5,10,10);
    ctx.fillStyle=fg();ctx.fillText(`${labels[i]||'Item '+(i+1)} (${Math.round((v/total)*100)}%)`,lx+16,ly);
  });
};
const sparkline=(el,values=[],opts={})=>{
  const s=setup(el,opts.height||48);if(!s)return;
  const {ctx,w,h}=s;const vs=values.map(Number).filter(Number.isFinite);if(!vs.length)return;
  const min=Math.min(...vs),max=Math.max(min+1e-6,...vs);
  ctx.strokeStyle=opts.color||colors()[0];ctx.lineWidth=1.8;ctx.beginPath();
  vs.forEach((v,i)=>{const x=(w-4)*(vs.length===1?0.5:i/(vs.length-1))+2;const y=h-4-(h-8)*((v-min)/(max-min));i?ctx.lineTo(x,y):ctx.moveTo(x,y);});
  ctx.stroke();
};
g.SageCharts={bar,line:(el,d)=>lineOrArea(el,d,false),area:(el,d)=>lineOrArea(el,d,true),pie,donut:(el,d)=>pie(el,{...d,donut:true}),sparkline};
})(window);"#;

const SAGE_UI_CSS: &str = r#"*,*::before,*::after{box-sizing:border-box}
html,body{margin:0;padding:0;background:var(--sage-bg);color:var(--sage-fg);font:13.5px/1.45 var(--sage-font-sans);-webkit-font-smoothing:antialiased}
.sage-page{padding:14px;display:flex;flex-direction:column;gap:12px}
.sage-card{background:var(--sage-surface);border:1px solid var(--sage-border);border-radius:var(--sage-radius);padding:12px}
.sage-grid{display:grid;gap:10px;grid-template-columns:repeat(auto-fit,minmax(160px,1fr))}
.sage-row{display:flex;align-items:center;gap:8px;flex-wrap:wrap}
.sage-between{display:flex;align-items:center;justify-content:space-between;gap:8px}
.sage-col{display:flex;flex-direction:column;gap:8px}
.sage-title{margin:0;font-size:15px;font-weight:600;color:var(--sage-fg)}
.sage-muted{color:var(--sage-muted);font-size:12px}
.sage-mono{font-family:var(--sage-font-mono)}
.sage-kpi{font-size:24px;font-weight:650;letter-spacing:-0.02em;color:var(--sage-fg);font-variant-numeric:tabular-nums}
.sage-badge{display:inline-flex;align-items:center;gap:4px;padding:2px 7px;border-radius:999px;font-size:11px;font-weight:500;background:var(--sage-mark-bg);color:var(--sage-accent)}
.sage-badge-ok{background:rgba(107,184,123,.16);color:var(--sage-success)}
.sage-badge-warn{background:rgba(229,164,59,.16);color:var(--sage-warning)}
.sage-badge-err{background:rgba(224,93,93,.16);color:var(--sage-danger)}
.sage-btn{appearance:none;border:1px solid var(--sage-border);background:var(--sage-surface);color:var(--sage-fg);border-radius:6px;padding:5px 10px;font:500 12px/1.2 var(--sage-font-sans);cursor:pointer;transition:background .12s ease,border-color .12s ease}
.sage-btn:hover{border-color:var(--sage-accent)}
.sage-btn-primary{background:var(--sage-accent);border-color:var(--sage-accent);color:#fff}
.sage-btn-primary:hover{filter:brightness(1.08)}
.sage-input{border:1px solid var(--sage-border);background:var(--sage-bg);color:var(--sage-fg);border-radius:6px;padding:5px 9px;font:12.5px/1.3 var(--sage-font-sans)}
.sage-input:focus{outline:1.5px solid var(--sage-accent);border-color:var(--sage-accent)}
.sage-tabs{display:inline-flex;gap:4px;padding:3px;border-radius:7px;background:var(--sage-bg);border:1px solid var(--sage-border)}
.sage-tab{border:0;background:transparent;color:var(--sage-muted);padding:4px 9px;border-radius:5px;font:500 12px/1.2 var(--sage-font-sans);cursor:pointer}
.sage-tab[aria-selected="true"],.sage-tab.active{background:var(--sage-surface);color:var(--sage-fg)}
.sage-table{width:100%;border-collapse:collapse;font-size:12.5px;font-variant-numeric:tabular-nums}
.sage-table th,.sage-table td{padding:7px 9px;text-align:left;border-bottom:1px solid var(--sage-border)}
.sage-table th{color:var(--sage-muted);font-weight:500;font-size:11.5px}
.sage-divider{height:1px;background:var(--sage-border);width:100%}
.sage-chart{width:100%;min-height:180px}
"#;

pub const RUNTIME_ASSETS: &[RuntimeAsset] = &[
    RuntimeAsset {
        name: PREACT_HTM_ASSET,
        path: "/_sage/lib/preact-htm.min.js",
        content_type: "application/javascript; charset=utf-8",
        body: PREACT_HTM_JS.as_bytes(),
    },
    RuntimeAsset {
        name: CHARTS_ASSET,
        path: "/_sage/lib/sage-charts.min.js",
        content_type: "application/javascript; charset=utf-8",
        body: SAGE_CHARTS_JS.as_bytes(),
    },
    RuntimeAsset {
        name: UI_CSS_ASSET,
        path: "/_sage/lib/sage-ui.css",
        content_type: "text/css; charset=utf-8",
        body: SAGE_UI_CSS.as_bytes(),
    },
];

pub fn offline_runtime_total_bytes() -> usize {
    RUNTIME_ASSETS.iter().map(|asset| asset.body.len()).sum()
}

pub fn resolve_runtime_asset(target: &str) -> Option<&'static RuntimeAsset> {
    if target.contains(['?', '#', '\\', '%', '\0']) || target.contains("..") {
        return None;
    }
    let name = target.strip_prefix(SANDBOX_LIB_PREFIX)?;
    if name.is_empty() || name.contains('/') {
        return None;
    }
    RUNTIME_ASSETS.iter().find(|asset| asset.name == name)
}
