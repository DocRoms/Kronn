/**
 * KT-2523 — `window.kronn`, the one interface of an Artifact with Kronn, placed inside the
 * bridge whose variables it reads. Its contract is `backend/src/core/page_runtime/core.d.ts`;
 * an exported page gets the same object from `core.js`, where every operation is refused.
 * Each operation resolves to `{ok:true,value}` or `{ok:false,error:{code,message}}`.
 */
export const pageApiRuntime = (commentChars: number, linkChars: number) => `const pageApi=(()=>{
    const ok=value=>({ok:true,value});
    const no=(code,message)=>({ok:false,error:{code,message}});
    const op=fn=>async(...args)=>{
      try{return await fn(...args);}
      catch(error){return no(error&&typeof error.code==='string'?error.code:'failed',error instanceof Error?error.message:'This could not be done.');}
    };
    // null: not told yet.
    const known={data:()=>latest,runs:()=>runsTold?runs.slice():null,theme:()=>getAttribute.call(document.documentElement,'data-theme')};
    const listeners={data:new Set(),runs:new Set(),theme:new Set()};
    const call=(each,value)=>{try{each.fn(value);}catch(error){console.error(error);}};
    const tell=name=>Array.from(listeners[name]).forEach(each=>call(each,known[name]()));
    const on=(name,fn)=>{
      const all=typeof name==='string'&&Object.hasOwn(listeners,name)?listeners[name]:null;
      if(!all||typeof fn!=='function'){console.error("kronn.on takes 'data', 'runs' or 'theme', and a function.");return ()=>{};}
      const each={fn};
      all.add(each);
      // Once the caller holds off(): what is already known.
      queueMicrotask(()=>{const value=known[name]();if(all.has(each)&&value!==null)call(each,value);});
      return ()=>{all.delete(each);};
    };
    const first=name=>known[name]()!==null?Promise.resolve(true):new Promise(resolve=>{
      const each={fn:()=>{clearTimeout(timer);listeners[name].delete(each);resolve(true);}};
      const timer=setTimeout(()=>{listeners[name].delete(each);resolve(false);},30000);
      listeners[name].add(each);
    });
    const late=()=>no('timeout','Kronn did not answer in time.');
    const notReady=()=>no('kronn_unavailable','Kronn is not connected to this page yet. Try again.');
    const noClick=()=>no('needs_click','This is asked from a click, and one click asks for one thing.');
    // A browser that cannot prove a click is refused at once, as the host would without a word.
    const live=()=>!linkPort?notReady():userActivation&&userActivation.isActive?null:noClick();
    const once=()=>!linkPort?notReady():spendGesture()?null:noClick();
    // What a person decides in Kronn. Without an answer, it may have been done.
    const waits=new Map();
    // An answer meant for an earlier document of this frame never fits.
    const self=Math.random().toString(36).slice(2,12)+Date.now().toString(36);
    let seq=0;
    const ask=(type,fields)=>new Promise(resolve=>{
      seq+=1;
      const id=type+'-'+self+'-'+seq;
      const timer=setTimeout(()=>{waits.delete(id);resolve(no('outcome_unknown','Kronn did not answer: it may have been done.'));},600000);
      waits.set(id,answer=>{clearTimeout(timer);waits.delete(id);resolve(answer);});
      portPost.call(linkPort,{type:'kronn:page-'+type,version:1,channel_id:channel,request_id:id,...fields});
    });
    const answered=(id,answer)=>{const wait=waits.get(id);if(wait)wait(answer);};
    const invalid=message=>no('invalid_request',message);
    const decide=async(runId,decision,comment)=>{
      if(typeof runId!=='string'||!runId||runId.length>128||gateDecisions.indexOf(decision)<0)return invalid('Unknown run or decision.');
      const refused=once();
      if(refused)return refused;
      return ask('gate',{run_id:runId,decision,comment:typeof comment==='string'?comment.slice(0,${commentChars}):null});
    };
    const openLink=url=>{
      const refused=live();
      if(refused)return refused;
      let to;
      try{to=new URL(String(url),document.baseURI);}catch(_error){return invalid('This is not an address.');}
      if(!/^https?:$/.test(to.protocol)||to.username||to.password||to.href.length>${linkChars})return invalid('Only a web address can be opened.');
      portPost.call(linkPort,{type:'kronn:page-open-link',version:1,channel_id:channel,url:to.href});
      return ok(null);
    };
    const chosen=new Map();
    const setPref=(key,value)=>{
      if(prefKeys.indexOf(key)<0||typeof value!=='boolean')return invalid('Unknown preference, or not a boolean.');
      const refused=live();
      if(refused)return refused;
      if(!latest||!latest.page||typeof latest.page.id!=='string')return notReady();
      portPost.call(linkPort,{type:'kronn:page-pref',version:1,channel_id:channel,page_id:latest.page.id,key,value});
      chosen.set(key,value);
      return ok(null);
    };
    const save=(name,value,options)=>{
      const version=options===undefined||options===null?undefined:options.ifVersion;
      if(version!==undefined&&typeof version!=='string')return invalid('ifVersion is the version a save answered with.');
      const json=name==='save'?pageState.encode(value):undefined;
      return pageState.request(name,json,version).then(done=>({...ok(done.value),version:done.version}));
    };
    const group=(getters,methods)=>{
      const made={};
      Object.keys(getters).forEach(name=>Object.defineProperty(made,name,{enumerable:true,get:getters[name]}));
      Object.keys(methods).forEach(name=>{made[name]=op(methods[name]);});
      return Object.freeze(made);
    };
    const api=Object.freeze({
      available:true,
      version:1,
      data:group({current:known.data},{
        async get(name){
          if(!await first('data'))return late();
          const all=latest.datasets||{};
          return typeof name==='string'&&Object.hasOwn(all,name)?ok(all[name]):no('not_found','This page has no data '+String(name));
        },
        async refresh(name){
          if(typeof name!=='string'||!name||name.length>80)return invalid('Name the data to refresh.');
          return once()||ask('refresh',{dataset:name});
        },
      }),
      runs:group({current:known.runs},{
        async list(){
          if(!document.querySelector('meta[name="kronn-runs"]'))return no('not_declared','This page does not declare <meta name="kronn-runs">.');
          return await first('runs')?ok(known.runs()):late();
        },
      }),
      gates:group({},{decide}),
      prefs:group({},{
        async get(key){
          if(prefKeys.indexOf(key)<0)return invalid('Unknown preference.');
          if(!await first('data'))return late();
          const kept=chosen.has(key)?chosen.get(key):(latest.prefs||{})[key];
          return ok(typeof kept==='boolean'?kept:null);
        },
        set:setPref,
      }),
      links:group({},{open:openLink}),
      files:group({},{
        get:given=>{
          const path=String(given);
          let timer;
          const wait=new Promise(resolve=>{timer=setTimeout(()=>{resolve(late());pageFiles.giveUp(path);},300000);});
          return Promise.race([pageFiles.file(path).then(ok),wait]).finally(()=>clearTimeout(timer));
        },
      }),
      save:group({},{get:()=>save('load'),set:(value,options)=>save('save',value,options),clear:options=>save('clear',undefined,options)}),
      on,
      // Before this contract: both reject.
      file:pageFiles.file,
      state:pageState.api,
    });
    Object.defineProperty(window,'kronn',{configurable:true,writable:true,enumerable:true,value:api});
    return {tell,answered,ok,no,decide,openLink,setPref};
  })();`;
