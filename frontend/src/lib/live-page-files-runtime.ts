/**
 * KT-2075 — the part of a page's files that lives in its frame, placed inside the bridge
 * (which defines `channel`). The frame cannot reach the network: it names a file, the host
 * reads it and hands over the bytes. Pictures wait until they come near the screen.
 */
export const PAGE_FILES_RUNTIME = `const pageFiles=(()=>{
    const self=Math.random().toString(36).slice(2)+Date.now().toString(36);
    const waits=new Map(),asked=new Map(),blobs=new Map(),own=new Set(),held=new WeakMap(),pending=new Set();
    const nativeFetch=window.fetch;
    const setAttr=Element.prototype.setAttribute;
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
    addEventListener('message',event=>{
      const message=event.data;
      if(event.source!==parent||!message||message.type!=='kronn:page-file'||message.version!==1||message.channel_id!==channel)return;
      const wait=waits.get(message.request_id);
      if(!wait)return;
      waits.delete(message.request_id);
      if(!(message.blob instanceof Blob)){wait.reject(refusal(message.code==='not_found'?'not_found':'unreadable',wait.name));return;}
      const url=makeUrl(message.blob);
      own.add(url);
      blobs.set(url,message.blob);
      wait.resolve(Object.freeze({url,blob:message.blob}));
    });
    const address=ref=>{const at=ref.indexOf('#');return file(at<0?ref:ref.slice(0,at)).then(got=>got.url+(at<0?'':ref.slice(at)));};
    const candidates=value=>value.split(/,\\s+/).map(part=>part.trim()).filter(Boolean);
    const resolved=(name,ref)=>name!=='srcset'?address(ref):Promise.all(candidates(ref).map(part=>{
      const at=part.search(/\\s/);
      const source=at<0?part:part.slice(0,at);
      return isRef(source)?address(source).then(url=>url+(at<0?'':part.slice(at))):part;
    })).then(parts=>parts.join(', '));
    const namesOf=element=>element.tagName==='IMG'||(element.tagName==='SOURCE'&&element.parentElement&&element.parentElement.tagName==='PICTURE')?['src','srcset']
      :element.tagName==='image'?['href','xlink:href']:null;
    const marker=name=>'data-kronn-'+(name==='xlink:href'?'href':name);
    const load=element=>{
      const mine=held.get(element);
      pending.delete(element);
      if(near)near.unobserve(element);
      return mine?Promise.all(Object.keys(mine).map(name=>{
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
    const siblings=element=>element.parentElement&&element.parentElement.tagName==='PICTURE'?Array.from(element.parentElement.querySelectorAll('source')).filter(source=>held.has(source)):[];
    const arrive=element=>{siblings(element).forEach(load);load(element);};
    const near=typeof IntersectionObserver==='function'?new IntersectionObserver(entries=>entries.forEach(entry=>{if(entry.isIntersecting)arrive(entry.target);}),{rootMargin:'1000px'}):null;
    // What is not laid out never comes near: a picture kept to be drawn on a canvas, a closed panel.
    const schedule=element=>{
      if(!near||!element.isConnected||element.getAttribute('loading')==='eager')return void load(element);
      pending.add(element);
      if(element.tagName==='SOURCE'){
        const image=element.parentElement.querySelector('img');
        if(image)near.observe(image);else load(element);
        return;
      }
      near.observe(element);
      if(document.readyState==='complete')unseen();
    };
    let sweeping=false;
    const unseen=()=>{
      if(sweeping)return;
      sweeping=true;
      setTimeout(()=>{sweeping=false;pending.forEach(element=>{
        if(element.tagName!=='SOURCE'&&(!element.isConnected||element.getClientRects().length===0))arrive(element);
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
        node.querySelectorAll('img,picture>source,image').forEach(look);
      });
    })).observe(document,{childList:true,subtree:true,attributes:true,attributeFilter:['src','srcset','href','xlink:href']});
    // new Image().src='…' is outside the document, where no observer sees it.
    const native=Object.getOwnPropertyDescriptor(HTMLImageElement.prototype,'src');
    if(native&&native.set)Object.defineProperty(HTMLImageElement.prototype,'src',{configurable:true,enumerable:true,
      get(){const mine=held.get(this);return mine&&mine.src&&mine.src.done===null?mine.src.ref:native.get.call(this);},
      set(value){const text=String(value);if(isRef(text))take(this,'src',text);else{release(this,'src');native.set.call(this,text);}}});
    const decode=HTMLImageElement.prototype.decode;
    if(decode)HTMLImageElement.prototype.decode=function(){return held.has(this)?load(this).then(()=>decode.call(this)):decode.call(this);};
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
    Object.defineProperty(window,'kronn',{configurable:true,writable:true,enumerable:true,value:Object.freeze({file})});
    const asData=blob=>new Promise((resolve,reject)=>{const reader=new FileReader();reader.onload=()=>resolve(reader.result);reader.onerror=()=>reject(reader.error);reader.readAsDataURL(blob);});
    return {
      /** Every picture still waiting, on screen or not. */
      all(){
        const loads=[];
        document.querySelectorAll('img,picture>source,image').forEach(element=>{look(element);if(held.has(element))loads.push(load(element));});
        return Promise.all(loads).then(()=>Promise.all(Array.from(document.images).map(image=>held.has(image)&&decode?decode.call(image).catch(()=>{}):null)));
      },
      /** Puts the bytes in a copy of the document: a blob: address means nothing outside the frame. */
      freeze(root){
        const copies=root.querySelectorAll('img,image');
        const work=[];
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
        root.querySelectorAll('[data-kronn-src],[data-kronn-srcset],[data-kronn-href]').forEach(copy=>['src','srcset','href'].forEach(name=>copy.removeAttribute('data-kronn-'+name)));
        return Promise.all(work);
      },
    };
  })();`;
