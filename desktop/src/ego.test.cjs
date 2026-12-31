const test=require('node:test');
const assert=require('node:assert/strict');
const vm=require('node:vm');
const fs=require('node:fs');
const source=fs.readFileSync(require.resolve('./ego.mjs'),'utf8');
async function check(ownership){
  let result;
  const context={request:{name:'sample'},cmRead:()=>{},
    listTaskSpaces:async()=>[{name:'sample',ownership}],
    useTaskSpace:async()=>({page:()=>({evaluate:async()=>({authState:'authenticated',body:'private'})})}),
    console:{log:s=>result=s}};
  await vm.runInNewContext('(async()=>{'+source+'})()',context);
  return JSON.parse(result.slice('CM3_RESULT'.length));
}
test('Ego never takes control of a user session or returns content',async()=>{
  for(const owner of ['user','agentDelegatedToUser'])assert.deepEqual(await check(owner),{state:'unavailable'});
  assert.deepEqual(await check('agent'),{state:'authenticated'});
});
