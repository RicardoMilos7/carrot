// Direct host lifecycle tests using a fake scalar guest on a real browser DOM.
import {mountRadish} from "./packages/radish/browser/host.mjs";
const enc=new TextEncoder(), dec=new TextDecoder();
let sentAnnouncement=false;
let events=[], closed=false, width,height,dirty=true;
const packet=()=>{
  const bytes=new Uint8Array(16+4*width*height); const v=new DataView(bytes.buffer);
  [width,height,0,height].forEach((w,i)=>v.setUint32(i*4,w,true));
  for(let i=16;i<bytes.length;i+=4) bytes.set([30,60,90,255],i);
  return bytes;
};
let mode="cpu", errors=[];
const fixture={instantiate: async (_,opts)=>({
  run(){return 0},
  callExport(n,...p){
    if(n==="radish_web_start"||n==="radish_web_resize"){ width=Math.round(p[0]*p[2]);height=Math.round(p[1]*p[2]);dirty=true;return 0; }
    if(n==="radish_web_stop") { closed=true;return 0; }
    if(n==="radish_web_event") {
       events.push(p.concat(dec.decode(opts.functions.get("radish.read_event_text")())));
       dirty=true; return p[0]===4 && p[4]>0 ? 1 : 0;
    }
    if(n==="radish_web_frame"){
      if(!dirty) return 0;
      dirty=false;
      opts.functions.get("radish.present_accessibility")(enc.encode(JSON.stringify({
       editing:true, nodes:[{id:1,parent:0,role:"textbox",name:"Draft",value:"draft",enabled:true,canFocus:true,canEdit:true,focused:true,x:0,y:0,width:30,height:30}]
      })));
      if (!sentAnnouncement) {
        sentAnnouncement = true;
        opts.functions.get("radish.announce")(enc.encode("pDraft ready <safe>"));
      }
      if(mode==="gpu") return 2;
      if(mode==="partial") {
        const bytes=packet().slice(0,16+width*4);
        new DataView(bytes.buffer).setUint32(12,1,true);
        opts.functions.get("radish.present_rgba")(bytes);
      } else {
        opts.functions.get("radish.present_rgba")(packet());
      }
      return 1;
    }
  },
  dispose(){}
})};
export async function verify(){
 const canvas=document.createElement("canvas");
 canvas.style.cssText="width:60px;height:40px";
 document.body.append(canvas);
 const outcome=[];
 const instance=await mountRadish({canvas,module:fixture,gpu:{},onRendererChanged:x=>outcome.push(x),onError:e=>errors.push(String(e))});
 const until=async f=>{for(let i=0;i<30;i++){if(f())return;await new Promise(requestAnimationFrame)}throw Error("condition timeout: "+JSON.stringify({events,errors,outcome}))};
 await until(()=>instance.renderer==="canvas2d");
 if(canvas.getContext("2d").getImageData(0,0,1,1).data.join(",")!=="30,60,90,255") throw Error("wrong pixel");
 const textbox=document.querySelector("[role=textbox]");
 if(textbox.getAttribute("aria-label")!=="Draft") throw Error("wrong semantic role");
 const polite=document.querySelector('[aria-live="polite"]');
 await until(()=>polite?.textContent==="Draft ready <safe>");
 if(polite.children.length || document.querySelector('[aria-live="assertive"]')?.textContent) throw Error("announcement inserted markup or used wrong priority");
 const rect=canvas.getBoundingClientRect();
 canvas.dispatchEvent(new PointerEvent("pointerdown",{clientX:rect.left+3,clientY:rect.top+4,button:0,pointerId:1,bubbles:true}));
 const mouse=(type,button,keys={})=>canvas.dispatchEvent(new MouseEvent(type,{clientX:rect.left+5,clientY:rect.top+6,button,cancelable:true,bubbles:true,...keys}));
 const packets=run=>{const at=events.length;run();return JSON.stringify(events.slice(at).map(x=>x.slice(0,5)));};
 const expectPackets=(run,wanted)=>{const got=packets(run);if(got!==JSON.stringify(wanted))throw Error("mouse packets "+got);};
 // 26 and 27 are a press and a release, then x, y, the modifier bits and the button from 1.
 expectPackets(()=>{mouse("mousedown",1);mouse("mouseup",1);},[[26,5,6,0,2],[27,5,6,0,2]]);
 expectPackets(()=>mouse("mousedown",3,{ctrlKey:true}),[[26,5,6,2,4]]);
 // A plain right press is the contextmenu event, and a modified one is not sent twice.
 expectPackets(()=>{mouse("mousedown",2);mouse("contextmenu",2);},[[14,5,6,0,0]]);
 expectPackets(()=>{mouse("mousedown",2,{ctrlKey:true});mouse("contextmenu",2,{ctrlKey:true});},[[26,5,6,2,3]]);
 const proxy=document.querySelector("[data-radish-ime]");
 if(document.activeElement!==proxy)throw Error("IME not focused");
 proxy.dispatchEvent(new InputEvent("beforeinput",{inputType:"insertText",data:"🥕",cancelable:true,bubbles:true}));
 proxy.dispatchEvent(new CompositionEvent("compositionstart",{bubbles:true}));
 proxy.dispatchEvent(new CompositionEvent("compositionupdate",{bubbles:true,data:"x"}));
 proxy.dispatchEvent(new CompositionEvent("compositionend",{bubbles:true,data:"é"}));
 proxy.dispatchEvent(new InputEvent("beforeinput",{inputType:"insertFromComposition",data:"é",cancelable:true,bubbles:true}));
 if(events.filter(x=>x[0]===7).map(x=>x[5]).join(",")!=="🥕,é")throw Error("wrong input "+JSON.stringify(events));
 for (const [dy,prevented] of [[1.375,true],[-2,false]]) {
    const wheel=new WheelEvent("wheel",{deltaY:dy,cancelable:true});
    canvas.dispatchEvent(wheel);
    if(wheel.defaultPrevented!==prevented || events.at(-1)[4]!==dy*1000)throw Error("wheel ownership");
 }
 mode="gpu";dirty=true;
 await until(()=>instance.renderer==="webgpu");
 if(instance.canvas===canvas||canvas.isConnected)throw Error("GPU canvas not isolated");
 instance.canvas.style.width="73px";
 mode="cpu";dirty=true;
 await until(()=>instance.renderer==="canvas2d");
 if(instance.canvas!==canvas||!canvas.isConnected)throw Error("CPU canvas not restored");
 if(Math.abs(canvas.getBoundingClientRect().width-73)>1)throw Error("fallback lost current layout");
 mode="partial";dirty=true;
 await until(()=>errors.length>0);
 if(!errors[0].includes("incomplete")) throw Error("invalid frame not refused");
 if(!closed||!instance.closed||document.querySelector("[data-radish-ime], [aria-live]"))throw Error("teardown");
 const cancelled = new AbortController();
 let finishLoad;
 let staleGuestRan = false;
 let staleGuestDisposed = false;
 const delayed = mountRadish({
     canvas, renderer:"canvas2d", signal:cancelled.signal,
     module:{instantiate:() => new Promise(resolve => { finishLoad = resolve; })},
 });
 cancelled.abort();
 finishLoad({run(){staleGuestRan = true;}, dispose(){staleGuestDisposed = true;}});
 let rejected = false;
 try { await delayed; } catch (error) { rejected = error.name === "AbortError"; }
 if (!rejected || staleGuestRan || !staleGuestDisposed) throw Error("cancelled mount leaked a late guest");
 const css = document.createElement("style");
 css.textContent = ".sized-canvas { width: 61px; }";
 document.head.append(css);
 const configuredCanvas = document.createElement("canvas");
 configuredCanvas.className = "sized-canvas";
 document.body.append(configuredCanvas);
 let reads = 0, start, config = 1 | (321 << 1) | (123 << 15);
 const configFixture = {async instantiate() { return {
     run() { return 0; },
     hasExport(name) { return name === "radish_web_config"; },
     callExport(name, ...args) {
         if (name === "radish_web_config") { reads++; return config; }
         if (name === "radish_web_start") start = args;
         return 0;
     },
     dispose() {},
 }; }};
 const configured = await mountRadish({canvas: configuredCanvas, module: configFixture, gpu: {}});
 if (reads !== 1 || start[0] !== 61 || start[1] !== 123 || (start[3] & 1) !== 1) {
     throw Error("guest config or stylesheet precedence: " + JSON.stringify({reads, start}));
 }
 configured.dispose();
 if (configuredCanvas.style.height || configuredCanvas.height !== 150) throw Error("guest config style leaked");
 const overridden = await mountRadish({canvas: configuredCanvas, module: configFixture, gpu: {}, renderer: "auto"});
 if (reads !== 2 || (start[3] & 1) !== 0) throw Error("host renderer override ignored");
 overridden.dispose();
 // IDL properties normalize absent, empty, invalid and leading-zero content
 // attributes. Restoring those numbers changes selector matching and DOM state.
 for (const [w, h] of [[null,null],["",""],["auto","invalid"],["0061","00042"]]) {
     for (const [name,val] of [["width",w], ["height",h]]) {
         if (val === null) configuredCanvas.removeAttribute(name);
         else configuredCanvas.setAttribute(name,val);
     }
     for (let n=0;n<2;n++) {
         const check=await mountRadish({canvas:configuredCanvas,module:configFixture,renderer:"canvas2d"});
         configuredCanvas.width=39; configuredCanvas.height=41;
         check.dispose();
         if (configuredCanvas.getAttribute("width")!==w || configuredCanvas.getAttribute("height")!==h ||
             configuredCanvas.style.width || configuredCanvas.style.height ||
             configuredCanvas.matches("canvas:not([height])")!==(h===null)) throw Error("canvas attribute restoration");
     }
 }
 config = 1 << 29;
 let badConfig = false;
 try { await mountRadish({canvas: configuredCanvas, module: configFixture, gpu: {}}); }
 catch (error) { badConfig = error instanceof RangeError; }
 if (!badConfig || configuredCanvas.style.height) throw Error("invalid guest config was not refused");
 // A finite deadline must fire even without DOM input. Subsequent static
 // frames park, and an external resize wakes exactly one new turn.
 const clockCanvas=document.createElement("canvas");
 document.body.append(clockCanvas);
 let startedAt=0, fired=0, turns=0, need=120, stops=0;
 const clockGuest={async instantiate(){return {
     run(){return 0;},dispose(){},hasExport:n=>n==="radish_web_next_frame_ms",
     callExport(n,d){
         if(n==="radish_web_start"){startedAt=performance.now();return 0;}
         if(n==="radish_web_frame"){turns++;need-=d;if(need<=0&&!fired)fired=performance.now();return 0;}
         if(n==="radish_web_next_frame_ms")return fired?-1:Math.ceil(need);
         if(n==="radish_web_stop")stops++;
         return 0;
     }
 };}};
 const clockApp=await mountRadish({canvas:clockCanvas,module:clockGuest,renderer:"canvas2d"});
 await until(()=>!!fired);
 if(fired-startedAt<95 || turns>8)throw Error("deadline fired early or polled every frame");
 const settled=turns;await new Promise(r=>setTimeout(r,150));
 if(turns!==settled)throw Error("deadline did not park");
 clockCanvas.style.width="89px";await until(()=>turns>settled);
 clockCanvas.remove();await until(()=>clockApp.closed);
 if(stops!==1)throw Error("parked app teardown");
 css.remove();
 configuredCanvas.remove();
 return "Radish browser host lifecycle passed";
}
