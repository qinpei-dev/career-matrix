// Loaded after platforms.js by scripts/ego_status.py. No navigation or takeover.
async function currentStatus(){
  const space=(await listTaskSpaces()).find(x=>x.name===request.name);
  if(!space || ['user','agentDelegatedToUser'].includes(space.ownership))return {state:'unavailable'};
  const tab=(await useTaskSpace(space.name)).page('p1');
  const result=await tab.evaluate(cmRead,[]);
  const state=['authenticated','guest','verification'].includes(result?.authState)?result.authState:'unknown';
  return {state};
}
console.log('CM3_RESULT'+JSON.stringify(await currentStatus()));
