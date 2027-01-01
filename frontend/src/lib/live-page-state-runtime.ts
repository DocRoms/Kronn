/** KT-2177. Only JSON text crosses the frame. Each response port belongs to the
 * requesting document even when the iframe is reused for another Artifact. */
/** The most a person can allow in Settings (`MAX_PAGE_STATE_MB`): the server applies the limit they set. */
export const PAGE_STATE_BYTES = 32_000_000;

export const pageStateRuntime = (channel: string) => `const pageState=(()=>{
    const fail=(code,message)=>Object.assign(new Error(message),{code});
    const invalid=()=>fail('invalid_json','Save a JSON value, with finite numbers and plain arrays or objects.');
    const encode=value=>{
      let text;
      try{
        text=JSON.stringify(value,function(key,item){
          const original=this[key];
          if(original===null||typeof original==='boolean'||typeof original==='string'||Number.isFinite(original))return item;
          if(typeof original!=='object'||original!==item)throw invalid();
          const proto=Object.getPrototypeOf(item);
          if(!Array.isArray(item)&&proto!==null&&proto!==Object.prototype)throw invalid();
          return item;
        });
      }catch(_error){throw invalid();}
      if(!text)throw invalid();
      if(text.length>${PAGE_STATE_BYTES}||new TextEncoder().encode(text).length>${PAGE_STATE_BYTES})
        throw fail('too_large','The save exceeds the most Kronn can keep (32 MB of UTF-8 JSON).');
      return text;
    };
    const request=(op,json)=>new Promise((resolve,reject)=>{
      const {port1,port2}=new MessageChannel();
      const timer=setTimeout(()=>{port1.close();reject(fail('unavailable','The save did not respond.'));},30000);
      port1.onmessage=event=>{
        clearTimeout(timer);
        port1.close();
        const result=event.data;
        if(!result.ok){reject(fail(result.code,result.message));return;}
        try{resolve(op==='load'?(result.json===null?null:parseJson(result.json)):undefined);}
        catch(_error){reject(fail('unreadable','The saved value could not be read.'));}
      };
      parent.postMessage({type:'kronn:page-state',version:1,channel_id:${JSON.stringify(channel).replaceAll('<', '\\u003c')},op,json},'*',[port2]);
    });
    return Object.freeze({load:()=>request('load'),save:async value=>request('save',encode(value)),clear:()=>request('clear')});
  })();`;
