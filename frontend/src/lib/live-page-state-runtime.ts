/** KT-2177. Only JSON text crosses the frame. Each response port belongs to the
 * requesting document even when the iframe is reused for another Artifact. */
/** The most a person can allow in Settings (`MAX_PAGE_STATE_MB`): the server applies the limit they set. */
export const PAGE_STATE_BYTES = 32_000_000;

export const pageStateRuntime = (channel: string) => `const pageState=(()=>{
    const fail=(code,message)=>Object.assign(new Error(message),{code});
    const wrong=(path,what)=>fail('invalid_json',(path||'The value')+' is '+what+': save finite numbers, text, booleans, null, and plain arrays or objects.');
    /** A property worth undefined is left out, as JSON does. Anything else JSON would change is refused. */
    const check=(value,path,within)=>{
      if(value===null||typeof value==='boolean'||typeof value==='string'||Number.isFinite(value))return;
      if(typeof value!=='object')throw wrong(path,typeof value==='number'?String(value):typeof value==='undefined'?'undefined':'a '+typeof value);
      if(within.has(value))throw wrong(path,'inside itself');
      const list=Array.isArray(value);
      const proto=Object.getPrototypeOf(value);
      if(!list&&proto!==null&&proto!==Object.prototype)throw wrong(path,'a '+(proto.constructor&&proto.constructor.name||'special object'));
      within.add(value);
      if(list)for(let i=0;i<value.length;i+=1)check(value[i],path+'['+i+']',within);
      else Object.keys(value).forEach(key=>{
        if(value[key]!==undefined)check(value[key],/^[A-Za-z_$][\\w$]*$/.test(key)?(path?path+'.':'')+key:path+'['+JSON.stringify(key)+']',within);
      });
      within.delete(value);
    };
    const encode=value=>{
      let text;
      try{check(value,'',new Set());text=JSON.stringify(value);}
      catch(error){throw error&&error.code==='invalid_json'?error:wrong('','too deep, or cannot be read');}
      if(text.length>${PAGE_STATE_BYTES}||new TextEncoder().encode(text).length>${PAGE_STATE_BYTES})
        throw fail('too_large','The save exceeds the most Kronn can keep (32 MB of UTF-8 JSON).');
      return text;
    };
    const request=(op,json,ifVersion)=>new Promise((resolve,reject)=>{
      const {port1,port2}=new MessageChannel();
      const timer=setTimeout(()=>{port1.close();reject(fail('unavailable','The save did not respond.'));},30000);
      port1.onmessage=event=>{
        clearTimeout(timer);
        port1.close();
        const result=event.data;
        if(!result.ok){reject(fail(result.code,result.message));return;}
        try{resolve({value:op==='load'&&result.json!==null?parseJson(result.json):null,version:result.version});}
        catch(_error){reject(fail('unreadable','The saved value could not be read.'));}
      };
      parent.postMessage({type:'kronn:page-state',version:1,channel_id:${JSON.stringify(channel).replaceAll('<', '\\u003c')},op,json,if_version:ifVersion},'*',[port2]);
    });
    const api=Object.freeze({
      load:async()=>(await request('load')).value,
      save:async value=>{await request('save',encode(value));},
      clear:async()=>{await request('clear');},
    });
    return {encode,request,api};
  })();`;
