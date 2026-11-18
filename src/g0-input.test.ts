import {test,expect} from 'vitest'
import {G0InputQueue,type G0Input} from './g0-input'
const input=(n:number,event='move'):G0Input=>({x:n,y:0,event,timestamp_ms:n})
const tick=()=>new Promise(resolve=>setTimeout(resolve,0))
test('the latest drag point replaces queued movement and down retires it',async()=>{
 const sent:G0Input[]=[];let release:()=>void=()=>{}
 const q=new G0InputQueue(v=>{sent.push(v);return new Promise<void>(r=>{release=r})},()=>{throw Error('overflow')})
 q.push(input(1));q.push(input(2));q.push(input(3));expect(sent.map(v=>v.x)).toEqual([1])
 q.push(input(4,'down'));q.push(input(5));release();await tick();expect(sent.map(v=>v.x)).toEqual([1,4]);release();await tick();expect(sent.map(v=>v.x)).toEqual([1,4,5]);q.stop();release()
})
test('discrete overflow and stopped queues cannot grow or resume',()=>{
 let overflow=0;const sent:G0Input[]=[]
 const q=new G0InputQueue(async v=>{sent.push(v);await new Promise(()=>{})},()=>{overflow++})
 for(let n=1;n<20;n++)q.push(input(n,n%2?'down':'up'))
 expect(overflow).toBe(1);expect(sent).toHaveLength(1)
 q.push(input(99));expect(sent).toHaveLength(1)
})
