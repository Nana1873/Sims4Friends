# player-role test: replay the session to CUT s, travel on TRAVEL_FILE, then answer the
# early "ready" like a host mod: assign, deletes of the player's objects, the captured copy, "copied".
# DELAY=s: the host "arrives" that much later (hello req after DELAY, copy on the second ready).
# NOCOPY=1: never answer (the loading screen must give up by itself).
import sys, os, time, struct; sys.path.insert(0,"mod/tools"); sys.dont_write_bytecode=True
import replay_host as rh
from sims4friends_mod import record, proto, wire, pbwire as p, gamehooks
port,token=proto.read_mod_config(sys.argv[1]); rec=record.read(sys.argv[2]); cut=float(sys.argv[3])*1000
rec.batches=[b for b in rec.batches if b[0]<cut]
COPY=sys.argv[6]; TRAVEL=sys.argv[7]
def records(path):
    d=open(path,"rb").read(); i=0; out=[]
    while i<len(d):
        l=struct.unpack("<I",d[i:i+4])[0]; out.append(d[i+4:i+4+l]); i+=4+l
    return out
def has(b,kind): return sum(1 for o,e in p.view_update_operations(b) if p.operation_type(o)==kind)
caps=records(COPY); first=[i for i,b in enumerate(caps) if has(b,41)>100][0]
copy=caps[first:[i for i,b in enumerate(caps) if i>=first and has(b,71)][0]+1]    # the money (71) comes last in a copy
def deletes(ids):
    out=b""
    for i in ids:
        ch=p.bytes_field(1, p.bytes_field(1, p.varint_field(1,1)+p.varint_field(2,i)))
        op=p.varint_field(1,1)+p.bytes_field(2,bytes.fromhex("0d00000000"))
        out+=p.bytes_field(1, ch+p.bytes_field(2,p.bytes_field(1,op)))
    return out
class R(rh.ReplayHost):
    travelled=False; due=None; readies=0
    def _send_due(self):
        super()._send_due()
        if not self.travelled and os.path.exists(TRAVEL):
            zone,sims=open(TRAVEL).read().split(":"); os.remove(TRAVEL); self.travelled=True; self.streaming=False
            self._control("travel",zone=int(zone),sims=[int(s) for s in sims.split(",")]); self.log("trip sent: %s %s"%(zone,sims))
        if self.due and time.time()>=self.due[0]:
            _t,msg=self.due; self.due=None; self._control("hello",save=msg["save"],req=True,version="x"); self.log("hello req (host there now)")
    def _on_control(self,message):
        if not self.travelled: return super()._on_control(message)
        self.log("after the trip: %s"%(str(message)[:300]))
        if message["t"]!="ready": return
        self.readies+=1
        if os.environ.get("NOCOPY"): return
        if os.environ.get("DELAY") and self.readies==1:
            self.due=(time.time()+float(os.environ["DELAY"]),message); self.log("host arrives in %s s"%os.environ["DELAY"]); return
        ids=sorted(set(int(i) for i in (message.get("view") or {}).get("object_ids") or ()))
        self._control("assign",sim_id=int(os.environ["PLAYER_SIM"]),sim_name="Player",shared=False,dirty=False,accepted=True,seq=self.seq)
        vid=gamehooks.ids().view_update
        self._send(proto.CH_STREAM, wire.encode_batch(self.seq,[(vid,deletes(ids))])); self.seq+=1
        if not os.environ.get("ONLYDEL"):
            self._send(proto.CH_STREAM, wire.encode_batch(self.seq,[(vid,b) for b in copy])); self.seq+=1
        self._control("copied",seq=self.seq-1)
        self.log("copy sent: %d removed, %d bytes, copied %d"%(len(ids),sum(map(len,copy)),self.seq-1))
r=R(rec,token,port=port,speed=float(sys.argv[4]),log=rh.Log(sys.argv[5],echo=False)); r.run()
