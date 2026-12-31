const test=require('node:test');
const assert=require('node:assert/strict');
const search=require('./site_search.js');
test('only the job search control can submit, with native input events',async()=>{
  const events=[];
  global.HTMLInputElement=class {
    get value(){return this.text}
    set value(v){this.text=v}
    getClientRects(){return [1]}
    dispatchEvent(e){events.push(e.type)}
  };
  const input=new HTMLInputElement();
  const button={innerText:'立即沟通',getClientRects:()=>[1],querySelector:()=>null,closest:()=>null,isConnected:true,click:()=>events.push('search')};
  input.isConnected=true;
  input.parentElement={querySelectorAll:()=>[button]};
  global.document={querySelectorAll:()=>[input]};
  input.placeholder='搜索聊天';
  assert.equal(search('Python',true),'missing');
  input.placeholder='搜索职位';
  assert.equal(search('Python',true),'missing');
  button.innerText='搜 索';
  assert.equal(search('Python',false),'ready');
  assert.deepEqual(events,[]);
  assert.equal(search('Python',true),'submitted');
  await new Promise(r=>setTimeout(r,200));
  assert.equal(input.value,'Python');
  assert.deepEqual(events,['input','change','search']);
});
