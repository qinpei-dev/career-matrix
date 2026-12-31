const test=require('node:test');
const assert=require('node:assert/strict');
const vm=require('node:vm');
const fs=require('node:fs');
const ctx=vm.createContext({$:()=>({})});
vm.runInContext(fs.readFileSync(require.resolve('../ui/task-panel.js'),'utf8'),ctx);
test('batch state, cooldown, deadline and exhaustion survive the view boundary',()=>{
  for(const state of ['local_cooldown','batch_limit','exhausted','login_unknown','verification']){
    const t=ctx.safeTask({request_id:1,op:'jobs_scan',state:'complete',
      result:{next_batch_at:123,sites:{boss:state,sxs:'unexpected'},outcome:'exhausted'}});
    assert.equal(t.sites.boss,state);
    assert.equal(t.sites.sxs,undefined);
    assert.equal(t.result.next_batch_at,123);
    assert.equal(ctx.taskStatus(t),'已查完可用列表');
  }
});
test('a paused job allows a new search, active jobs block duplicates',()=>{
  for(const state of ['paused','partial','interrupted','queued','running']){
    vm.runInContext(`taskLoaded=true;cmTasks=[{op:'jobs_scan',state:'${state}'}]`,ctx);
    assert.equal(ctx.isTaskBlocked(),['queued','running'].includes(state));
  }
});
