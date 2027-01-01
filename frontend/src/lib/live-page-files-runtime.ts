import { SRCSET_PARTS } from './live-page-files';

/**
 * KT-2075 — the part of a page's files that lives in its frame, placed inside the bridge
 * (which defines `channel`). The frame cannot reach the network: it names a file, the host
 * reads it and hands over the bytes. They wait until they come near the screen. Video and
 * sound are asked for only when the page may play them (KT-2062).
 */
export const pageFilesRuntime = (media: boolean) => `const pageFiles=(()=>{
    const self=Math.random().toString(36).slice(2)+Date.now().toString(36);
    const waits=new Map(),asked=new Map(),blobs=new Map(),own=new Set(),held=new WeakMap(),pending=new Set();
    const nativeFetch=window.fetch;
    const setAttr=Element.prototype.setAttribute;
    // What the page asked for and never had, for the export to say.
    const missing=new Set();
    let seq=0;
    const LIBRARY=/^kronn-asset:/i;
    const isRef=value=>{const text=String(value).trim();return LIBRARY.test(text)||(text!==''&&!/^(?:[a-z][a-z0-9+.-]*:|\\/\\/|[#?])/i.test(text));};
    // A Blob address read again by a loader: fetch() is closed to the frame, these bytes are already in it.
    const makeUrl=URL.createObjectURL&&URL.createObjectURL.bind(URL);
    const dropUrl=URL.revokeObjectURL&&URL.revokeObjectURL.bind(URL);
    if(makeUrl)URL.createObjectURL=object=>{const url=makeUrl(object);if(object instanceof Blob)blobs.set(url,object);return url;};
    if(dropUrl)URL.revokeObjectURL=url=>{if(own.has(String(url)))return;blobs.delete(String(url));dropUrl(url);};
    const refusal=(code,path)=>Object.assign(new Error(code==='not_found'?'This page has no file '+path:'The file could not be read: '+path),{code,path});
    /** The same path asked twice is the same answer; a refusal can be asked again. */
    const file=path=>{
      const name=String(path).trim();
      const known=asked.get(name);
      if(known)return known;
      const answer=new Promise((resolve,reject)=>{
        seq+=1;
        const id=self+':'+seq;
        waits.set(id,{name,resolve,reject});
        parent.postMessage({type:'kronn:page-file-request',version:1,channel_id:channel,request_id:id,path:name},'*');
      });
      asked.set(name,answer);
      answer.catch(()=>asked.delete(name));
      return answer;
    };
    /** Kronn did not answer: whoever still waits for this file is told, and it can be asked again. */
    const giveUp=path=>{
      const name=String(path).trim();
      asked.delete(name);
      Array.from(waits).forEach(([id,wait])=>{if(wait.name===name){waits.delete(id);wait.reject(refusal('unreadable',name));}});
    };
    addEventListener('message',event=>{
      const message=event.data;
      if(event.source!==parent||!message||message.type!=='kronn:page-file'||message.version!==1||message.channel_id!==channel)return;
      const wait=waits.get(message.request_id);
      if(!wait)return;
      waits.delete(message.request_id);
      if(message.code==='not_found')missing.add(wait.name);
      if(!(message.blob instanceof Blob)){wait.reject(refusal(message.code==='not_found'?'not_found':'unreadable',wait.name));return;}
      const url=makeUrl(message.blob);
      own.add(url);
      blobs.set(url,message.blob);
      wait.resolve(Object.freeze({url,blob:message.blob}));
    });
    const address=ref=>{const at=ref.indexOf('#');return file(at<0?ref:ref.slice(0,at)).then(got=>got.url+(at<0?'':ref.slice(at)));};
    const candidates=value=>Array.from(value.matchAll(new RegExp(${JSON.stringify(SRCSET_PARTS)},'g')),part=>part[2]?part[1]+' '+part[2]:part[1]);
    const resolved=(name,ref)=>name!=='srcset'?address(ref):Promise.all(candidates(ref).map(part=>{
      const at=part.search(/\\s/);
      const source=at<0?part:part.slice(0,at);
      return isRef(source)?address(source).then(url=>url+(at<0?'':part.slice(at))):part;
    })).then(parts=>parts.join(', '));
    const plays=${media};
    const isMedia=element=>element.tagName==='VIDEO'||element.tagName==='AUDIO';
    const namesOf=element=>{
      if(element.tagName==='IMG')return ['src','srcset'];
      if(element.tagName==='image')return ['href','xlink:href'];
      if(isMedia(element))return plays?['src','poster']:['poster'];
      const parent=element.tagName==='SOURCE'?element.parentElement:null;
      return parent&&parent.tagName==='PICTURE'?['src','srcset']:parent&&isMedia(parent)&&plays?['src']:null;
    };
    const ALL='img,source,image,video,audio';
    const marker=name=>'data-kronn-'+(name==='xlink:href'?'href':name);
    const load=(element,only)=>{
      const mine=held.get(element);
      return mine?Promise.all(Object.keys(mine).filter(name=>!only||name===only).map(name=>{
        const entry=mine[name];
        if(entry.work)return entry.work;
        const put=value=>{
          if(held.get(element)!==mine||mine[name]!==entry)return;
          entry.done=value;
          setAttr.call(element,name==='xlink:href'?'href':name,value);
        };
        // Refused: the element gets its own path back, and says error as it would anywhere.
        entry.work=resolved(name,entry.ref).then(put,error=>{console.warn(error.message);put(entry.ref);if(error.code!=='not_found')throw error;});
        entry.work.catch(()=>{});
        return entry.work;
      })):Promise.resolve();
    };
    const sourcesOf=element=>{
      const holder=isMedia(element)?element:element.parentElement&&element.parentElement.tagName==='PICTURE'?element.parentElement:null;
      return holder?Array.from(holder.querySelectorAll('source')).filter(source=>held.has(source)):[];
    };
    /** Everything an element shows or plays. A player that gave up on its empty sources tries again. */
    const arrive=element=>{
      pending.delete(element);
      if(near)near.unobserve(element);
      const sources=sourcesOf(element);
      const late=sources.some(source=>held.get(source).src&&held.get(source).src.done===null);
      return Promise.all(sources.map(source=>load(source)).concat(load(element))).then(()=>{if(late&&isMedia(element))element.load();});
    };
    const anchorOf=element=>element.tagName!=='SOURCE'?element:isMedia(element.parentElement)?element.parentElement:element.parentElement.querySelector('img')||element;
    // Without a named root, a sandboxed frame ignores the margin.
    const near=typeof IntersectionObserver==='function'?new IntersectionObserver(entries=>entries.forEach(entry=>{if(entry.isIntersecting)arrive(entry.target).catch(()=>{});}),{root:document,rootMargin:'1000px'}):null;
    // What is not laid out never comes near: a picture kept to be drawn on a canvas, a closed panel.
    const schedule=part=>{
      const element=anchorOf(part);
      if(isMedia(element)&&element.preload==='none'&&!element.controls&&!element.autoplay)return void load(element,'poster');
      if(!near||!element.isConnected||element.tagName==='SOURCE'||element.getAttribute('loading')==='eager'){arrive(element).catch(()=>{});return;}
      pending.add(element);
      near.observe(element);
      if(document.readyState==='complete')unseen();
    };
    let sweeping=false;
    const unseen=()=>{
      if(sweeping)return;
      sweeping=true;
      setTimeout(()=>{sweeping=false;pending.forEach(element=>{
        if(!element.isConnected||element.getClientRects().length===0)arrive(element).catch(()=>{});
      });},0);
    };
    addEventListener('load',unseen);
    const take=(element,name,ref)=>{
      let mine=held.get(element);
      if(!mine)held.set(element,mine={});
      mine[name]={ref,done:null,work:null};
      setAttr.call(element,marker(name),ref);
      element.removeAttribute(name);
      schedule(element);
    };
    const release=(element,name)=>{
      const mine=held.get(element);
      if(!mine||!mine[name])return;
      delete mine[name];
      element.removeAttribute(marker(name));
    };
    const hasRef=(name,value)=>name==='srcset'?candidates(value).some(part=>isRef(part.split(/\\s/)[0])):isRef(value);
    const look=element=>{
      const names=namesOf(element);
      if(!names)return;
      names.forEach(name=>{
        const mine=held.get(element);
        const entry=mine&&mine[name];
        const value=element.getAttribute(name);
        if(value!==null){
          if(entry&&entry.done===value)return;
          if(hasRef(name,value))take(element,name,value);
          else release(element,name);
        }else if(!entry&&name!=='xlink:href'){
          const kept=element.getAttribute(marker(name));
          if(kept)take(element,name,kept);
        }
      });
    };
    new MutationObserver(records=>records.forEach(record=>{
      if(record.type==='attributes')return look(record.target);
      record.addedNodes.forEach(node=>{
        if(node.nodeType!==1)return;
        look(node);
        node.querySelectorAll(ALL).forEach(look);
      });
    })).observe(document,{childList:true,subtree:true,attributes:true,attributeFilter:['src','srcset','href','xlink:href','poster']});
    // new Image().src='…' is outside the document, where no observer sees it.
    const watchSrc=type=>{
      const native=type&&Object.getOwnPropertyDescriptor(type.prototype,'src');
      if(native&&native.set)Object.defineProperty(type.prototype,'src',{configurable:true,enumerable:true,
        get(){const mine=held.get(this);return mine&&mine.src&&mine.src.done===null?mine.src.ref:native.get.call(this);},
        set(value){const text=String(value);if(isRef(text))take(this,'src',text);else{release(this,'src');native.set.call(this,text);}}});
    };
    watchSrc(window.HTMLImageElement);
    if(plays){
      watchSrc(window.HTMLMediaElement);
      const play=HTMLMediaElement.prototype.play;
      HTMLMediaElement.prototype.play=function(){return held.has(this)||sourcesOf(this).length?arrive(this).then(()=>play.call(this)):play.call(this);};
      const Sound=function(source){const sound=document.createElement('audio');sound.preload='auto';if(source!==undefined)sound.src=source;return sound;};
      Sound.prototype=HTMLAudioElement.prototype;
      window.Audio=Sound;
    }
    const decode=HTMLImageElement.prototype.decode;
    if(decode)HTMLImageElement.prototype.decode=function(){return held.has(this)?arrive(this).then(()=>decode.call(this)):decode.call(this);};
    // Loaders name files through fetch(): a page's own file is answered here, anything else stays refused.
    const reference=input=>{
      const url=typeof input==='string'?input:input&&(input.href||input.url);
      if(typeof url!=='string')return null;
      if(blobs.has(url)||isRef(url))return url;
      try{const base=new URL('.',document.baseURI).href;return url.startsWith(base)&&url.length>base.length?url.slice(base.length):null;}catch(_error){return null;}
    };
    window.fetch=(input,init)=>{
      const name=reference(input);
      if(name===null)return nativeFetch.call(window,input,init);
      const answer=blob=>new Response(blob,{headers:{'content-type':blob.type||'application/octet-stream','content-length':String(blob.size)}});
      if(blobs.has(name))return Promise.resolve(answer(blobs.get(name)));
      return file(name).then(got=>answer(got.blob),error=>{if(error.code==='not_found')return new Response('',{status:404});throw new TypeError(error.message);});
    };
    const asData=blob=>new Promise((resolve,reject)=>{const reader=new FileReader();reader.onload=()=>resolve(reader.result);reader.onerror=()=>reject(reader.error);reader.readAsDataURL(blob);});
    return {
      giveUp,
      file,
      missing:()=>Array.from(missing),
      /** Every picture still waiting, on screen or not; a video gives its poster only. */
      all(){
        const loads=[];
        document.querySelectorAll(ALL).forEach(element=>{
          look(element);
          if(!held.has(element)||(element.tagName==='SOURCE'&&isMedia(element.parentElement)))return;
          loads.push(isMedia(element)?load(element,'poster'):load(element));
        });
        return Promise.all(loads).then(()=>Promise.all(Array.from(document.images).map(image=>{
          const mine=held.get(image);
          const entry=mine&&(mine.src||mine.srcset);
          return entry&&decode&&entry.done&&entry.done!==entry.ref?decode.call(image).catch(()=>{throw refusal('unreadable',entry.ref);}):null;
        })));
      },
      /** Puts the bytes in a copy of the document: a blob: address means nothing outside the frame. */
      freeze(root){
        const swaps=[];
        const copies=root.querySelectorAll('img,image');
        const work=[];
        // Paper plays nothing: a video leaves the picture it shows now.
        const films=root.querySelectorAll('video');
        document.querySelectorAll('video').forEach((film,index)=>{
          const copy=films[index];
          const box=film.getBoundingClientRect();
          const still=document.createElement('img');
          still.className=film.className;
          still.style.cssText=film.style.cssText;
          still.alt=film.getAttribute('aria-label')||film.title||'';
          if(box.width>0)still.style.width=box.width+'px';
          if(box.height>0)still.style.height=box.height+'px';
          still.style.objectFit=still.style.objectFit||'contain';
          let shown='';
          const poster=film.getAttribute('poster')||'';
          if(film.readyState>=2&&film.videoWidth>0&&(film.currentTime>0||!poster)){
            try{
              const frame=document.createElement('canvas');
              frame.width=film.videoWidth;frame.height=film.videoHeight;
              frame.getContext('2d').drawImage(film,0,0);
              shown=frame.toDataURL('image/png');
            }catch(_error){}
          }
          still.src=shown||poster;
          if(copy)swaps.push([copy,still]);
          if(!shown&&blobs.has(poster))work.push(asData(blobs.get(poster)).then(data=>setAttr.call(still,'src',data)));
        });
        document.querySelectorAll('img,image').forEach((element,index)=>{
          const copy=copies[index];
          if(!copy)return;
          const url=element.tagName==='IMG'?element.currentSrc||element.src:element.getAttribute('href')||'';
          const at=url.indexOf('#');
          const blob=blobs.get(at<0?url:url.slice(0,at));
          if(!blob)return;
          copy.removeAttribute('srcset');
          copy.removeAttribute('loading');
          if(copy.parentElement&&copy.parentElement.tagName==='PICTURE')copy.parentElement.querySelectorAll('source').forEach(source=>source.remove());
          work.push(asData(blob).then(data=>setAttr.call(copy,element.tagName==='IMG'?'src':'href',data+(at<0?'':url.slice(at)))));
        });
        swaps.forEach(([copy,still])=>copy.replaceWith(still));
        root.querySelectorAll('[data-kronn-src],[data-kronn-srcset],[data-kronn-href],[data-kronn-poster]').forEach(copy=>['src','srcset','href','poster'].forEach(name=>copy.removeAttribute('data-kronn-'+name)));
        return Promise.all(work);
      },
    };
  })();`;
