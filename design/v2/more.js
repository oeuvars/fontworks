(()=>{
const S=new URLSearchParams(location.search).get('s')||'overview';
const scr=['palette','export','prefs'].includes(S)?'overview':S;
const $=id=>document.getElementById(id);
const ring=`<svg class="ring" viewBox="0 0 100 66" preserveAspectRatio="none"><path d="M8 34C6 16 30 5 52 6c24 1 42 10 41 28-1 17-22 27-46 26C25 59 9 50 7 36c0-4 3-9 9-12" fill="none" stroke="#CF2A2F" stroke-width="1.6" vector-effect="non-scaling-stroke"/></svg>`;
const minus=v=>String(v).replace('-','−');

/* ---------- sidebar ---------- */
const NAV=[['overview','Glyphs','2,148'],['editor','Drawing'],['kerning','Spacing','4,310'],['features','Features','38'],['masters','Masters','4'],['info','Font info'],['preview','Preview'],['problems','Problems','7',1]];
const TOOLS=[['scripts','Scripts','5'],['bitmaps','Bitmaps','3']];
const link=([k,l,n,bad],on)=>`<a data-s="${k}" class="${on?'on':''}">${l}${n?` <span class="n ${bad?'bad':''}">${n}</span>`:''}</a>`;
const show=`<div class="grp">Show</div>${link(['','Edited','23'])}${link(['','Empty','96'])}${link(['','Built from components','612'])}${link(['','Flagged','7',1])}<hr><div class="grp">Writing systems</div>${link(['','Latin','1,284'])}${link(['','Cyrillic','412'])}${link(['','Greek','298'])}${link(['','Symbols','154'])}`;
const tagged=(rows,onIdx)=>rows.map(([t,l],i)=>`<a class="${i===onIdx?'on':''}"><span><span class="tag">${t}</span>${l}</span></a>`).join('');
const CTX={
 features:`<div class="grp">In this font</div>${tagged([['kern','Kerning'],['liga','Ligatures'],['calt','Contextual alternates'],['ss01','Single-storey a'],['salt','Stylistic alternates'],['onum','Oldstyle figures'],['smcp','Small caps'],['mark','Mark positioning'],['mkmk','Mark to mark']],1)}`,
 masters:`<div class="grp">Axes</div>${tagged([['wght','Weight 400 to 700'],['ital','Italic 0 to 1']],-1)}`,
 preview:`<div class="grp">Proof texts</div>${['Pangrams','Spacing strings','Kerning stress','Headlines','Body copy','Figures and tables','Accented Latin','Cyrillic sample'].map((l,i)=>link(['',l],i===4)).join('')}`,
 problems:`<div class="grp">Checks</div>${[['All','7'],['Outlines','3'],['Metrics','1'],['Masters','1'],['Features','1'],['Encoding','1']].map(([l,n],i)=>link(['',l,n],i===0)).join('')}<hr><div class="grp">Severity</div>
  <a><span><span class="sev e"></span>Errors</span><span class="n">2</span></a><a><span><span class="sev w"></span>Warnings</span><span class="n">3</span></a><a><span><span class="sev i"></span>Notes</span><span class="n">2</span></a>`,
 scripts:`<div class="grp">In this font</div>${['round_coordinates.py','set_sidebearings.py','copy_anchors.py','build_accents.py','export_proofs.py'].map((l,i)=>`<a class="${i===1?'on':''}"><span class="mono" style="font-size:12px">${l}</span></a>`).join('')}`,
 bitmaps:`<div class="grp">Strikes</div>${[['12 px','2,148'],['16 px','2,148'],['24 px','2,148']].map(([l,n],i)=>link(['',l,n],i===2)).join('')}`,
};
const mainOn=NAV.concat(TOOLS).some(([k])=>k===scr)?scr:'overview';
$('side').innerHTML=NAV.map(r=>link(r,r[0]===mainOn)).join('')+'<hr>'+TOOLS.map(r=>link(r,r[0]===mainOn)).join('')+'<hr>'+(CTX[scr]||show);

/* ---------- title bar ---------- */
const extra={features:'Features',masters:'Masters',preview:'Preview',problems:'Problems',scripts:'set_sidebearings.py',bitmaps:'Bitmaps'};
if(extra[scr]) $('tabsp').insertAdjacentHTML('beforebegin',`<div class="tab" data-t="${scr}">${extra[scr]}</div>`);
if(scr==='masters') document.querySelectorAll('.tb .masters span').forEach(s=>s.classList.remove('on'));

/* ---------- screens ---------- */
const sheet=document.querySelector('.sheet');
const add=(id,html,cls='')=>sheet.insertAdjacentHTML('beforeend',`<div class="screen ${cls}" id="${id}">${html}</div>`);
const tblock=(cols,cells)=>`<div class="tblock" style="position:static;grid-template-columns:${cols};border:0;border-top:1px solid var(--graphite)">${cells.map(([a,b,c])=>`<div><small>${a}</small><b class="${c||''}">${b}</b></div>`).join('')}</div>`;

/* START */
const recent=[['Georgia Revival','Georgia,serif','UFO','4','2,148','Today'],['Tamarind Sans','Avenir Next,sans-serif','UFO','2','1,312','Yesterday'],['Halden Mono','Menlo,monospace','OTF','1','864','3 days ago'],['Okafor Display','Didot,serif','UFO','3','1,020','Last week'],['Field Notes Script','Snell Roundhand,cursive','SFD','1','402','Last month'],['Kiln Grotesk','Futura,sans-serif','Glyphs','6','2,904','Last month']];
add('start',`<div class="st-l"><h1>Fontworks</h1>
 <div class="grid" style="grid-template-columns:1fr"><div><b>New font</b><span>⌘N</span></div><div><b>Open…</b><span>⌘O</span></div><div><b>Import OTF, TTF or UFO…</b><span>⇧⌘I</span></div></div>
 <div class="drop">Drop a font file</div></div>
 <div class="st-r"><div class="rec head"><div>Recent</div><div>Format</div><div>Masters</div><div>Edited</div></div>
 ${recent.map(([n,f,fmt,m,g,e],i)=>`<div class="rec ${i===0?'on':''}"><div><div class="spc" style="font-family:${f}">Hamburgefonstiv</div><div class="nm">${n} <span style="color:var(--lead);font-weight:400">${g} glyphs</span></div></div><div><b>${fmt}</b></div><div><b>${m}</b></div><div><b>${e}</b></div></div>`).join('')}</div>`);

/* FEATURES */
const fea=['<span class="kw">languagesystem</span> DFLT dflt;','<span class="kw">languagesystem</span> latn dflt;','',
 '<span class="kw">lookup</span> <span class="nm">liga_latin</span> {','    <span class="kw">sub</span> f f i <span class="kw">by</span> f_f_i;','    <span class="kw">sub</span> f f l <span class="kw">by</span> f_f_l;','    <span class="kw">sub</span> f f <span class="kw">by</span> f_f;',
 '    <span class="kw">sub</span> f i <span class="kw">by</span> fi;','    <span class="kw">sub</span> f l <span class="kw">by</span> fl;','    <span class="kw">sub</span> T h <span class="kw">by</span> T_h;','} <span class="nm">liga_latin</span>;','',
 '<span class="kw">lookup</span> <span class="nm">liga_discretionary</span> {','    <span class="kw">sub</span> c t <span class="kw">by</span> c_t;','    <span class="kw">sub</span> s t <span class="kw">by</span> s_t;','    <span class="kw">sub</span> Q u <span class="kw">by</span> Q_u;','} <span class="nm">liga_discretionary</span>;','',
 '<span class="kw">feature</span> liga {','    <span class="kw">lookup</span> <span class="nm">liga_latin</span>;','} liga;','','<span class="kw">feature</span> dlig {','    <span class="kw">lookup</span> <span class="nm">liga_discretionary</span>;','} dlig;'];
add('features',`<div class="pane-l">
 <table class="tbl"><tr><th>Lookup</th><th>Type</th><th>Scripts</th><th style="text-align:right">Rules</th></tr>
  <tr class="on"><td>liga_latin</td><td>Ligature substitution</td><td class="l">latn, DFLT</td><td style="text-align:right">6</td></tr>
  <tr><td>liga_discretionary</td><td>Ligature substitution</td><td class="l">latn</td><td style="text-align:right">3</td></tr></table>
 <div class="strip"><b class="mono" style="font-size:12px">features.fea</b><span class="sp"></span><span>Compiled 0.04 s ago</span></div>
 <div class="code" id="fcode">${fea.map((l,i)=>`<div class="${i===7?'on':''}">${l||' '}</div>`).join('')}</div></div>
 <div class="insp"><div class="try">office fifty<br>The <u>fl</u>uff</div>
  <div class="run">o <b>f_f_i</b> c e space f <b>fi</b> f t y<br>T h e space f <b>fl</b> u f f</div>
  <div class="mtx"><div class="cap"><span>Active in this proof</span></div>
   <div class="grid" style="grid-template-columns:1fr 1fr"><div><small>kern</small><b>On, 4 pairs</b></div><div><small>liga</small><b>On, 3 rules</b></div><div><small>dlig</small><b>Off</b></div><div><small>onum</small><b>Off</b></div></div></div>
  <div style="flex:1"></div>
  ${tblock('1fr 1fr 1fr',[['Feature','liga'],['Lookups','1'],['Rules','6'],['Scripts','latn, DFLT'],['Problems','1','red'],['Source','features.fea']])}</div>`);

/* MASTERS */
const inst=[['Regular','400','0',''],['Medium','500','0','-webkit-text-stroke:.5px'],['SemiBold','568','0','-webkit-text-stroke:1.1px'],['Bold','700','0','font-weight:700'],['Italic','400','1','font-style:italic'],['Bold Italic','700','1','font-weight:700;font-style:italic']];
add('masters',`<div class="pane-l">
 <div class="interp"><div class="cap"><span>Interpolated at wght 568, ital 0</span></div><div class="s">Hamburgefonstiv</div></div>
 <div class="dsp" id="dsp"></div>
 <div class="inst"><table class="tbl"><tr><th>Instance</th><th>wght</th><th>ital</th><th>Specimen</th><th>Export</th></tr>
  ${inst.map(([n,w,it,st],i)=>`<tr class="${i===2?'on':''}"><td>${n}</td><td>${w}</td><td>${it}</td><td class="g" style="${st}">Hamburg</td><td><span class="chk on"></span></td></tr>`).join('')}</table></div></div>
 <div class="insp"><div class="hero" id="gcmp"></div>
  <div class="mtx"><div class="cap"><span>Cannot interpolate, Regular to Bold</span></div>
   <table class="tbl"><tr class="on"><td class="g" style="width:40px">g</td><td>82 points against 84</td></tr><tr><td class="g">ß</td><td>Contour order differs</td></tr><tr><td class="g">@</td><td>Start point moved</td></tr></table></div>
  <div class="acts"><span class="act pri">Open g in both</span><span class="act">Match start points</span></div>
  ${tblock('1fr 1fr 1fr',[['Location','568, 0','blue'],['Instance','SemiBold'],['Masters','4'],['Axes','wght, ital'],['Instances','6'],['Incompatible','3','red']])}</div>`);

/* PREVIEW */
add('preview',`<div class="pane-l"><div class="wfall">
 <i>72</i><div style="font-size:72px;line-height:1.05">Quiet harbours</div>
 <i>36</i><div style="font-size:36px;line-height:1.15">Tavern keepers in Lyon took every order.</div>
 <i>18</i><div style="font-size:18px;line-height:1.5;max-width:62ch">The ferry left at dawn, and by the time the fog lifted the town had already gone back to its business: nets mended on the quay, bread in the windows, and the bell at Saint Jude striking a quarter hour late, as it had for forty years.</div>
 <i>12</i><div style="font-size:12px;line-height:1.6;columns:2;column-gap:28px">Nobody in the harbour office could say exactly when the clock had started losing time. Some blamed the salt, which got into everything; others said the keeper had simply stopped winding it on Sundays. Either way, the town adjusted. Fishermen set out by the tide and the light, shopkeepers by the bell, and visitors, who never knew, by their phones, which were always right and therefore always early. In 1987 a committee of eleven met to discuss repairs and adjourned after 3 hours without a vote.</div>
 <i>9</i><div style="font-size:9px;line-height:1.55;max-width:120ch">Fig. 4. Monthly landings at the north quay, 1981 to 1990, in tonnes. Figures for 1984 are estimates; the ledger for that year was lost in the flood of 12 March. Sources: harbour office, fisheries board, and the private records of J. Okafor.</div>
 </div></div>
 <div class="insp"><div class="mtx"><div class="cap"><span>Setting</span></div>
  <div class="grid" style="grid-template-columns:1fr 1fr"><div><small>Master</small><b>Regular</b></div><div><small>Compare with</small><b>None</b></div><div><small>Line height</small><b>1.5</b></div><div><small>Tracking</small><b>0</b></div><div><small>Paper</small><b>Sheet</b></div><div><small>Width</small><b>62 characters</b></div></div></div>
  <div class="mtx"><div class="cap"><span>OpenType</span></div>
  <div class="grid" style="grid-template-columns:1fr 1fr 1fr"><div><small>kern</small><b>On</b></div><div><small>liga</small><b>On</b></div><div><small>calt</small><b>On</b></div><div><small>onum</small><b>Off</b></div><div><small>smcp</small><b>Off</b></div><div><small>ss01</small><b>Off</b></div></div></div>
  <div style="flex:1"></div><div class="acts"><span class="act">Print proof</span><span class="act">Save as PDF</span></div>
  ${tblock('1fr 1fr 1fr',[['Text','Body copy'],['Sizes','72 to 9'],['Words','214']])}</div>`);

/* PROBLEMS */
const probs=[['e','k','Contour runs the wrong way','Outlines','Reverse'],['e','Ç','Open contour at the cedilla join','Outlines','Close',1],['w','Ấ','Taller than Win ascent by 66 units','Metrics','Set Win ascent'],['w','g','82 points here, 84 in Bold','Masters','Open both'],['w','fi','Ligature has no caret position','Features','Add caret'],['i','uni0435','Same outline as e','Encoding','Make component'],['i','T','No point at the top extreme','Outlines','Add extremes']];
add('problems',`<div class="pane-l"><table class="tbl"><tr><th style="width:34px"></th><th style="width:90px">Glyph</th><th>Problem</th><th>Check</th><th style="width:150px">Fix</th></tr>
 ${probs.map(([s,g,p,c,f,on])=>`<tr class="${on?'on':''}"><td><span class="sev ${s}"></span></td><td class="${g.length>2?'mono':'g'}" style="${g.length>2?'font-size:12px':''}">${g}</td><td>${p}</td><td class="l">${c}</td><td><a>${f}</a></td></tr>`).join('')}</table></div>
 <div class="insp"><div class="hero" id="pcc"></div>
  <div class="uses" style="line-height:1.5;color:var(--ink)">The cedilla contour ends 4 units short of where it starts. Open contours fill unpredictably and fail export to OTF.</div>
  <div class="acts"><span class="act pri">Close contour</span><span class="act">Open in editor</span></div>
  <div class="list" style="padding:0 14px 12px"><p><span class="chk"></span>Ignore this check for Ç</p></div>
  ${tblock('1fr 1fr 1fr',[['Glyph','Ccedilla'],['Check','Outlines'],['Severity','Error','red']])}</div>`);

/* SCRIPTS */
const py=['<span class="kw">import</span> fontworks','',
 'font = fontworks.<span class="nm">current_font</span>()','spacing = {','    <span class="st">"n"</span>: (<span class="nm">82</span>, <span class="nm">82</span>),','    <span class="st">"o"</span>: (<span class="nm">60</span>, <span class="nm">60</span>),','    <span class="st">"H"</span>: (<span class="nm">96</span>, <span class="nm">96</span>),','}','',
 '<span class="cm"># Copy sidebearings from each control glyph to its group</span>',
 '<span class="kw">for</span> control, (left, right) <span class="kw">in</span> spacing.<span class="nm">items</span>():','    <span class="kw">for</span> glyph <span class="kw">in</span> font.<span class="nm">group_of</span>(control):','        glyph.left_bearing = left','        glyph.right_bearing = right','',
 '<span class="kw">print</span>(<span class="st">f"Updated {font.edited_count} glyphs"</span>)'];
add('scripts',`<div class="pane-l"><div class="strip"><b class="mono" style="font-size:12px">set_sidebearings.py</b><span>Python 3.12</span><span class="sp"></span><span class="act pri" style="font-style:normal">Run ⌘R</span></div>
 <div class="code">${py.map((l,i)=>`<div class="${i===12||i===13?'on':''}">${l||' '}</div>`).join('')}</div>
 <div class="console"><div class="strip"><b>Console</b></div><div class="out"><div class="p">&gt;&gt;&gt; run set_sidebearings.py</div><div>Updated 164 glyphs</div><div class="p">&gt;&gt;&gt; font["a"].width</div><div>1032</div><div>&gt;&gt;&gt; <span class="cur"></span></div></div></div></div>
 <div class="insp api"><div class="search">Search the API</div>
  ${[['current_font()','The font in the active window'],['font.group_of(name)','Glyphs that share a kerning class',1],['glyph.left_bearing','Read or set, in font units'],['glyph.contours','Contours with their points'],['font.generate(path)','Export OTF, TTF or WOFF2'],['font.masters','Masters with their axis locations']].map(([a,b,on])=>`<p class="${on?'on':''}"><b>${a}</b><span>${b}</span></p>`).join('')}
  <div style="flex:1"></div>${tblock('1fr 1fr 1fr',[['Last run','164 glyphs','blue'],['Time','0.18 s'],['Undo','One step']])}</div>`);

/* BITMAPS */
add('bitmaps',`<div class="pane-l"><div class="bm" id="bmp"></div></div>
 <div class="insp"><div class="actual"><div class="cap"><span>Actual size</span></div>
  <div style="font-size:24px">abcdefghij</div><div style="font-size:16px;margin-top:6px">abcdefghijklmnop</div><div style="font-size:12px;margin-top:6px">abcdefghijklmnopqrstu</div></div>
  <div class="mtx"><div class="grid" style="grid-template-columns:1fr 1fr"><div><small>Strike</small><b>24 px</b></div><div><small>Source</small><b>Regular outline</b></div><div><small>Auto-hint before raster</small><b>On</b></div><div class="hit"><small>Edited pixels</small><b>4</b></div></div></div>
  <div class="acts"><span class="act">Regenerate from outline</span></div>
  <div style="flex:1"></div>${tblock('1fr 1fr 1fr',[['Glyph','a'],['Advance','13 px'],['Rows','26']])}</div>`);

/* EXPORT slip */
const chk=(l,on)=>`<p><span class="chk ${on?'on':''}"></span>${l}</p>`;
sheet.parentElement.insertAdjacentHTML('beforeend',`<div class="slip big screen" id="xslip" style="left:240px;top:80px;width:700px">
 <div class="hd">Export Georgia Revival<span>13 files</span></div>
 <div class="cols"><div class="list"><div class="sub">Formats</div>${chk('OpenType CFF (.otf)',1)}${chk('TrueType (.ttf)',1)}${chk('WOFF2',1)}${chk('Variable TrueType',1)}${chk('UFO 3')}${chk('Bitmap strikes (.bdf)')}
  <div class="sub">Masters</div>${['Regular','Bold','Italic','Bold Italic'].map(m=>chk(m,1)).join('')}</div>
 <div><div class="sub">Processing</div><div class="grid" style="grid-template-columns:1fr 1fr"><div><small>Remove overlap</small><b>On</b></div><div><small>Auto-hint</small><b>On</b></div><div><small>Round to integers</small><b>On</b></div><div><small>Subroutinize CFF</small><b>On</b></div><div><small>Check problems first</small><b>On</b></div><div><small>Keep glyph names</small><b>Off</b></div></div>
  <div class="sub" style="margin-top:14px">Destination</div><div class="grid" style="grid-template-columns:1fr"><div><small>Folder</small><b>~/Fonts/GeorgiaRevival/2.104/</b></div><div><small>File names</small><b class="mono" style="font-size:12px">{family}-{style}.{ext}</b></div></div></div></div>
 <div class="ft"><span class="sev e"></span><span class="msg">2 errors stop the OTF export. <u>Show problems</u></span><span class="act">Cancel</span><span class="act pri">Export 13 files</span></div></div>`);

/* PREFERENCES slip */
const theme=(n,bg,fg,ink,on)=>`<div><div class="t ${on?'on':''}" style="background:${bg}"><i style="background:${fg};color:${ink};border-color:${ink}"></i></div><p>${n}${on?'<span>In use</span>':''}</p></div>`;
sheet.parentElement.insertAdjacentHTML('beforeend',`<div class="slip big screen" id="pslip" style="left:150px;top:50px;width:900px">
 <div class="hd">Preferences</div>
 <div class="pf"><div class="nav">${['General','Appearance','Editing','Grid and snapping','Export defaults','Shortcuts','Scripts','Updates'].map((l,i)=>`<p class="${i===1?'on':''}">${l}</p>`).join('')}</div>
 <div class="body2"><div class="list"><div class="sub">Sheet</div></div>
  <div class="sw">${theme('Film','#E2E6E4','#F8F9F7','#3A4043',1)}${theme('Vellum','#E9E4D8','#FBF8F1','#3B352C')}${theme('Night film','#1B1F21','#262B2E','#C9D1D3')}</div>
  <div class="list"><div class="sub" style="margin-top:16px">Interface</div></div>
  <div class="grid" style="grid-template-columns:repeat(3,1fr)"><div><small>Interface text</small><b>13 px</b></div><div><small>Specimen face</small><b>Georgia</b></div><div><small>Follow system appearance</small><b>Off</b></div></div>
  <div class="list"><div class="sub" style="margin-top:16px">Canvas</div></div>
  <div class="grid" style="grid-template-columns:repeat(3,1fr)"><div><small>Glyph fill</small><b>Tint</b></div><div><small>Dimension lines</small><b>On</b></div><div><small>Margin notes for problems</small><b>On</b></div><div><small>Point numbers</small><b>Off</b></div><div class="hit"><small>Handle size</small><b>7.6 px</b></div><div><small>Units</small><b>Font units</b></div></div>
  <div class="list"><div class="sub" style="margin-top:16px">Editing</div></div>
  <div class="grid" style="grid-template-columns:repeat(3,1fr)"><div><small>Arrow key step</small><b>1 unit</b></div><div><small>Shift step</small><b>10 units</b></div><div><small>Snap to</small><b>Metrics, points</b></div></div>
 </div></div></div>`);

if(S==='export'||S==='prefs'){ $('scrim').classList.add('on'); $(S==='export'?'xslip':'pslip').classList.add('on'); }
if(scr==='start'){ document.querySelector('.app').classList.add('start'); document.querySelector('.tb .font').textContent='Fontworks'; document.querySelector('.status').innerHTML='<span>6 recent fonts</span><span class="sp"></span><span>Version 0.1</span>'; }

/* ---------- layout-dependent drawing ---------- */
window.addEventListener('load',()=>{
 if(scr==='masters'){
  const el=$('dsp'), w=el.clientWidth, h=el.clientHeight;
  const x0=90, x1=w-70, y0=h-60, y1=46, X=v=>x0+(v-300)/(800-300)*(x1-x0), Y=v=>y0-v*(y0-y1);
  let o=`<svg width="${w}" height="${h}" style="position:absolute;inset:0">`;
  for(let v=300;v<=800;v+=100) o+=`<line x1="${X(v)}" x2="${X(v)}" y1="${y1-14}" y2="${y0+6}" stroke="#45B0DA" stroke-opacity=".25"/><text x="${X(v)}" y="${y0+24}" text-anchor="middle" font-family="IBM Plex Sans Condensed" font-style="italic" font-size="12" fill="#1C7EA8">${v}</text>`;
  [0,1].forEach(v=>o+=`<line x1="${x0-6}" x2="${x1}" y1="${Y(v)}" y2="${Y(v)}" stroke="#45B0DA" stroke-opacity="${v?.35:.9}"/><text x="${x0-14}" y="${Y(v)+4}" text-anchor="end" font-family="IBM Plex Sans Condensed" font-style="italic" font-size="12" fill="#1C7EA8">${v}</text>`);
  o+=`<text x="${x1}" y="${y0+44}" text-anchor="end" font-family="IBM Plex Sans Condensed" font-size="12" fill="#7A8286">wght</text><text x="${x0-14}" y="${y1-20}" text-anchor="end" font-family="IBM Plex Sans Condensed" font-size="12" fill="#7A8286">ital</text>`;
  o+=`<path d="M${X(400)} ${Y(0)}H${X(700)}V${Y(1)}H${X(400)}Z" fill="rgba(69,176,218,.08)" stroke="#3A4043"/>`;
  [[400,0,'Regular'],[700,0,'Bold'],[400,1,'Italic'],[700,1,'Bold Italic']].forEach(([a,b,n])=>o+=`<rect x="${X(a)-5}" y="${Y(b)-5}" width="10" height="10" fill="#000"/><text x="${X(a)+(a===400?-12:12)}" y="${Y(b)-10}" text-anchor="${a===400?'end':'start'}" font-family="IBM Plex Sans Condensed" font-size="13" fill="#000">${n}</text>`);
  [[500,0],[568,0]].forEach(([a,b])=>o+=`<circle cx="${X(a)}" cy="${Y(b)}" r="4" fill="${a===568?'#1C7EA8':'#F8F9F7'}" stroke="#1C7EA8" stroke-width="1.4"/>`);
  o+=`<line x1="${X(568)}" x2="${X(568)}" y1="${y1-14}" y2="${Y(0)}" stroke="#1C7EA8" stroke-dasharray="3 3"/>`;
  // dimension from Regular to the current location
  const dy=Y(0)-30; o+=`<line x1="${X(400)}" x2="${X(568)}" y1="${dy}" y2="${dy}" stroke="#45B0DA"/><path d="M${X(400)} ${dy}l6 -2.6v5.2z" fill="#45B0DA"/><path d="M${X(568)} ${dy}l-6 -2.6v5.2z" fill="#45B0DA"/><rect x="${(X(400)+X(568))/2-18}" y="${dy-8}" width="36" height="16" fill="#F8F9F7"/><text x="${(X(400)+X(568))/2}" y="${dy+4.5}" text-anchor="middle" font-family="IBM Plex Sans Condensed" font-style="italic" font-size="13" fill="#1C7EA8">168</text>`;
  o+=`<text x="${X(568)+8}" y="${y1-2}" font-family="IBM Plex Sans Condensed" font-style="italic" font-size="13" fill="#1C7EA8">SemiBold, 568</text>`;
  el.innerHTML=o+'</svg>';
  const g=$('gcmp'), gw=g.clientWidth, gh=g.clientHeight, fs=Math.min(gh*0.72,250);
  g.innerHTML=`<svg width="${gw}" height="${gh}" style="position:absolute;inset:0"><line x1="0" x2="${gw}" y1="${gh*0.6}" y2="${gh*0.6}" stroke="#45B0DA"/>
   <text x="${gw/2}" y="${gh*0.6}" text-anchor="middle" font-family="Georgia" font-size="${fs}" fill="none" stroke="#7A8286" stroke-width="1.2">g</text>
   <text x="${gw/2}" y="${gh*0.6}" text-anchor="middle" font-family="Georgia" font-weight="700" font-size="${fs}" fill="none" stroke="#000" stroke-width="1.4">g</text>
   <text x="14" y="22" font-family="IBM Plex Sans Condensed" font-size="12" fill="#7A8286">Regular, grey. Bold, black.</text></svg>
   <div style="position:absolute;left:${gw/2+fs*0.12}px;top:${gh*0.6-fs*0.6}px;width:${fs*0.3}px;height:${fs*0.2}px">${ring}</div>
   <span class="note" style="left:${gw/2+fs*0.02}px;top:${gh*0.6-fs*0.66-18}px">2 extra points in the ear</span>`;
 }
 if(scr==='problems'){
  const el=$('pcc'), w=el.clientWidth, h=el.clientHeight, fs=Math.min(h*0.7,260), by=h*0.68;
  el.innerHTML=`<svg width="${w}" height="${h}" style="position:absolute;inset:0;overflow:visible"><line x1="0" x2="${w}" y1="${by}" y2="${by}" stroke="#45B0DA"/><text id="cc" x="${w/2}" y="${by}" text-anchor="middle" font-family="Georgia" font-size="${fs}" fill="#000">Ç</text></svg>`;
  const bb=el.querySelector('#cc').getBBox(), cx=bb.x+bb.width*0.5, cy=by+fs*0.02;
  el.insertAdjacentHTML('beforeend',`<svg width="${w}" height="${h}" style="position:absolute;inset:0;overflow:visible"><path d="M${cx-24} ${cy}c0-16 14-22 26-21 13 1 22 9 21 21-1 13-13 20-26 19-12-1-20-8-21-17" fill="none" stroke="#CF2A2F" stroke-width="1.6"/><path d="M${cx+24} ${cy+6}L${cx+54} ${cy+40}H${w-14}" fill="none" stroke="#CF2A2F"/></svg>
   <span class="note" style="left:${cx+58}px;top:${cy+20}px">gap of 4 units</span>`);
 }
 if(scr==='features'){
  const line=$('fcode').children[7]; line.insertAdjacentHTML('beforeend',`<span class="note" style="left:360px;top:0">no caret position for fi</span>`);
 }
 if(scr==='bitmaps'){
  const W=18,H=26,c=document.createElement('canvas');c.width=W;c.height=H;const x=c.getContext('2d');x.font='24px Georgia';x.fillText('a',2,19);
  const d=x.getImageData(0,0,W,H).data, on=(i,j)=>d[(j*W+i)*4+3]>110, edited=new Set();
  [10,16].forEach(r=>{let n=0;for(let i=W-1;i>=0&&n<2;i--) if(on(i,r)){edited.add(i+','+r);n++;}});
  const cell=24, gw=W*cell, gh=H*cell, el=$('bmp');
  let o=`<div style="position:relative;width:${gw}px;height:${gh}px"><svg width="${gw}" height="${gh}" style="position:absolute;inset:0;overflow:visible">`;
  for(let j=0;j<H;j++)for(let i=0;i<W;i++){const k=edited.has(i+','+j); if(k||on(i,j)) o+=`<rect x="${i*cell}" y="${j*cell}" width="${cell}" height="${cell}" fill="${k?'#1C7EA8':'#000'}"/>`;}
  for(let i=0;i<=W;i++) o+=`<line x1="${i*cell}" x2="${i*cell}" y1="0" y2="${gh}" stroke="#C3CAC7" stroke-width=".7"/>`;
  for(let j=0;j<=H;j++) o+=`<line x1="0" x2="${gw}" y1="${j*cell}" y2="${j*cell}" stroke="${j===19?'#45B0DA':'#C3CAC7'}" stroke-width="${j===19?1.4:.7}"/>`;
  o+=`<rect x="0" y="0" width="${gw}" height="${gh}" fill="none" stroke="#3A4043"/>`;
  // ordinate rows from baseline
  [[19,'0','baseline'],[9,'10','x-height'],[3,'16','ascender'],[24,'−5','descender']].forEach(([r,v,n])=>o+=`<line x1="-30" x2="-6" y1="${r*cell}" y2="${r*cell}" stroke="#45B0DA"/><text x="-38" y="${r*cell+4}" text-anchor="end" font-family="IBM Plex Sans Condensed" font-style="italic" font-size="13" fill="#1C7EA8">${v}</text><text x="${gw+14}" y="${r*cell+4}" font-family="IBM Plex Sans Condensed" font-size="12" fill="#7A8286">${n}</text>`);
  const yd=gh+30, ax=15*cell; o+=`<line x1="0" x2="${ax}" y1="${yd}" y2="${yd}" stroke="#45B0DA"/><path d="M0 ${yd}l6 -2.6v5.2z" fill="#45B0DA"/><path d="M${ax} ${yd}l-6 -2.6v5.2z" fill="#45B0DA"/><line x1="${ax}" x2="${ax}" y1="${gh}" y2="${yd+8}" stroke="#45B0DA"/><rect x="${ax/2-26}" y="${yd-8}" width="52" height="16" fill="#F8F9F7"/><text x="${ax/2}" y="${yd+4.5}" text-anchor="middle" font-family="IBM Plex Sans Condensed" font-style="italic" font-size="13" fill="#1C7EA8">13 px</text>`;
  const e0=[...edited][0].split(',').map(Number); o+=`<path d="M${(e0[0]+1)*cell} ${e0[1]*cell+cell/2}L${gw+40} ${7*cell}H${gw+150}" fill="none" stroke="#1C7EA8"/><text x="${gw+44}" y="${7*cell-8}" font-family="IBM Plex Sans Condensed" font-style="italic" font-size="13" fill="#1C7EA8">4 pixels edited by hand</text>`;
  el.innerHTML=o+'</svg></div>';
 }
});
})();
