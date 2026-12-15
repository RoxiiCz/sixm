'use strict';
// Draws what client.luau sends; it never asks for focus or sends anything back.
const $=id=>document.getElementById(id);
const SVG='http://www.w3.org/2000/svg';
const OUTER=100,RANGE=75,LIST=6;
const root=$('map'),radar=$('radar'),near=$('near');
function el(tag,attrs,text){
  const e=document.createElementNS(SVG,tag);
  for(const [k,v] of Object.entries(attrs||{}))e.setAttribute(k,v);
  if(text!==undefined)e.textContent=text;
  return e;
}
const fmt=m=>(Math.round(m*10)/10)+' m';
function draw(m){
  const metres=typeof m.metres==='number'&&m.metres>0?m.metres:null;
  // The range ring sits at 3/4 of the map, so some of who is just outside shows too.
  const scale=(metres?RANGE/metres:RANGE/30);
  const rows=Array.isArray(m.rows)?m.rows:[];
  // All inside, also those past the rows the map has room for.
  const inside=Number.isInteger(m.inside)?m.inside:rows.filter(r=>r.inside).length;
  $('mode').textContent=m.mode?'Voice · '+m.mode:'Voice';
  $('summary').textContent=metres?fmt(metres)+' · '+inside+' in range':'range unknown';
  const parts=[el('circle',{r:OUTER,class:'ring'})];
  if(metres){
    parts.push(el('circle',{r:RANGE,class:'reach'}));
    parts.push(el('text',{x:0,y:-RANGE-3,class:'scale'},fmt(metres)));
  }
  parts.push(el('line',{x1:0,y1:-OUTER,x2:0,y2:-OUTER-8,class:'tick'}));
  parts.push(el('text',{x:0,y:-OUTER-10,class:'mark'},m.turned?'ahead':'N'));
  // Farthest first, so the nearest names are drawn on top.
  for(const r of rows.slice().reverse()){
    let x=r.x*scale,y=-r.y*scale;
    const out=Math.hypot(x,y)>OUTER-6;
    const g=el('g',{class:'who'+(r.inside?'':' far')+(out?' edge':'')+(r.talking?' on':'')});
    if(out){
      const a=Math.atan2(y,x);x=Math.cos(a)*(OUTER-6);y=Math.sin(a)*(OUTER-6);
      const deg=a*180/Math.PI+90;
      g.append(el('path',{d:'M0,-8 L5,5 L0,2 L-5,5 Z',transform:`translate(${x.toFixed(1)} ${y.toFixed(1)}) rotate(${deg.toFixed(0)})`}));
    }else{
      if(r.talking)g.append(el('circle',{cx:x.toFixed(1),cy:y.toFixed(1),r:9,class:'wave'}));
      g.append(el('circle',{cx:x.toFixed(1),cy:y.toFixed(1),r:5}));
    }
    g.append(el('text',{x:x.toFixed(1),y:(y-10).toFixed(1)},String(r.name)));
    parts.push(g);
  }
  parts.push(el('path',{d:'M0,-8 L6,6 L0,3 L-6,6 Z',class:'me'+(m.talking?' on':'')}));
  radar.replaceChildren(...parts);
  near.replaceChildren(...rows.slice(0,LIST).map(r=>{
    const li=document.createElement('li');
    li.className=(r.inside?'':'far')+(r.talking?' on':'');
    const name=document.createElement('span'),dot=document.createElement('i'),d=document.createElement('span');
    dot.setAttribute('aria-hidden','true');
    name.append(dot,String(r.name)+(r.talking?' (talking)':''));
    d.textContent=Math.round(r.d)+' m';
    li.append(name,d);return li;
  }));
  near.hidden=rows.length===0;
  $('hint').textContent=(m.key||'/voicemap')+' hides · /voicerange changes';
  root.hidden=false;
}
window.addEventListener('message',({data})=>{
  if(data?.type==='sixm-voicemap'&&data.map&&typeof data.map==='object')draw(data.map);
  else if(data?.type==='sixm-voicemap-hide')root.hidden=true;
});
