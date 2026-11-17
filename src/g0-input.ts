export type G0Input = { x:number; y:number; event:string; timestamp_ms:number }
// One active IPC, one replaceable hover sample, and at most four discrete
// transitions. No growing chain of pointer-move promises.
export class G0InputQueue {
  private active=false
  private move:G0Input|undefined
  private controls:G0Input[]=[]
  private stopped=false
  constructor(private send:(input:G0Input)=>Promise<unknown>,private overflow:()=>void){}
  push(input:G0Input){
    if(this.stopped)return
    if(input.event==='move'){this.move=input}else{
      this.move=undefined
      if(this.controls.length>=4){this.stop();this.overflow();return}
      this.controls.push(input)
    }
    void this.drain()
  }
  stop(){this.stopped=true;this.controls=[];this.move=undefined}
  private async drain(){
    if(this.active||this.stopped)return
    const next=this.controls.shift()??this.move
    if(!next)return
    if(next===this.move)this.move=undefined
    this.active=true
    try{await this.send(next)}catch{this.stop();this.overflow()}finally{this.active=false;if(!this.stopped)void this.drain()}
  }
}
