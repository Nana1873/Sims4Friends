# launcher of a host with two imitated players (1 and 2). Lines appended to CMD: "<player> <command> args..." 
import base64,sys,os,time,struct,select,socket,threading; sys.path.insert(0,"mod/tools"); sys.dont_write_bytecode=True
import replay_host as rh
from sims4friends_mod import photos, proto, wire, pbwire as p, gamehooks
port,token=proto.read_mod_config(sys.argv[1]); log=rh.Log(sys.argv[2],echo=False); CMD=sys.argv[3]; open(CMD,"w").close()
ids=gamehooks.ids(); watch=set(); seqs={1:0,2:0}; save={}
def tree(d,depth=0):
    out=[]
    for n,w,v,_s,_e in p.fields(d):
        if isinstance(v,int): out.append("%d=%d"%(n,v)); continue
        b=bytes(v); sub=None
        if len(b)>4 and len(b)!=8 and depth<6:
            try: sub=tree(b,depth+1)
            except Exception: sub=None
        out.append("%d{%s}"%(n,sub) if sub else "%d:%s"%(n,(str(struct.unpack("<Q",b)[0]) if len(b)==8 else b.hex()[:24])))
    return " ".join(out)
ls=socket.socket(); ls.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1); ls.bind(("127.0.0.1",port)); ls.listen(4)
while True:
    s,_=ls.accept(); kind,payload=rh._read_first_frame(s)
    if kind==proto.KIND_MOD_HELLO and proto.parse_json(payload,"h").get("token")==token: break
    s.close()
s.settimeout(None)
s.sendall(proto.json_frame(proto.KIND_SESSION, proto.Session(proto.ROLE_HOST,0,[proto.PeerInfo(0,"Host"),proto.PeerInfo(1,"Anna"),proto.PeerInfo(2,"Ben")]).to_obj()))
def ctl(pid,k,**f): s.sendall(proto.game_frame(pid,proto.CH_CONTROL,wire.encode_control(k,**f)))
asked={}
def cmd(pid,name,args):
    asked[pid]=time.time()
    seqs[pid]+=1; s.sendall(proto.game_frame(pid,proto.CH_COMMAND,wire.encode_command(seqs[pid],name,args))); log("-> %d %s %s"%(pid,name,args))
travelling={}; later=[]; epochs={}; stock_ids={}; import collections; cnt=collections.Counter(); cap=[None]
nping=nbytes=nframes=0; last=time.time(); rd=proto.FrameReader(); pos=0; ready=set()
while True:
    r,_,_=select.select([s],[],[],0.1)
    if r:
        data=s.recv(1<<18); nbytes+=len(data)
        if not data: log("disconnected"); break
        for kind,payload in rd.feed(data):
            if kind==proto.KIND_PING: s.sendall(proto.encode_frame(proto.KIND_PONG,payload)); nping+=1
            if kind!=proto.KIND_GAME: continue
            pid,ch,d=proto.parse_game(payload); d=bytes(d)
            if ch==proto.CH_CONTROL:
                m=wire.decode_control(d); log("<- %d control %s"%(pid,str(m)[:400]))
                if m.get("t")=="stock": log("<- %d stock in %s gone %s"%(pid,[t[0] for t in m.get("things",[])],m.get("gone")))
                if m["t"]=="ping": ctl(pid,"pong",id=m.get("id"))
                if m["t"]=="travel": travelling[pid]=time.time()+20; log("   %d travels along, reports in 20 s"%pid)
                if m["t"]=="hello":
                    save=m.get("save") or save
                    for q in ((pid,) if pid in (1,2) else (1,2)):
                        if q not in ready or m.get("req"):
                            ready.add(q); later.append((max(time.time(),travelling.pop(q,0)),q,dict(save)))
            elif ch==proto.CH_STREAM:
                nframes+=1
                for mid,b in wire.decode_batch(d)[1]:
                    if mid!=ids.view_update: 
                        if mid not in (86,): log("<- %d msg %d after %.1f s: %s"%(pid,mid,time.time()-asked.get(pid,time.time()),tree(b)[:60000] if mid in (6,40,41) else tree(b)[:3000]))
                        continue
                    if pid==1 and cap[0] is not None: cap[0].write(struct.pack("<I",len(b))+bytes(b)); cap[0].flush()
                    for op,entry in p.view_update_operations(b):
                        t=p.operation_type(op); cnt[(pid,t)]+=1
                        if len(op)>5000: log('<- %d large op %d (%d bytes) %s'%(pid,t,len(op),tree(bytes(op))[:20000]))
                        if t in (168,169,170) or any(struct.pack("<Q",w) in op or p.write_varint(w) in bytes(entry) for w in watch): log("<- %d op %d (%d bytes)%s"%(pid,t,len(op),(" "+tree(bytes(op))[:3000]) if (t==16 or t not in (3,4,5,6,7,8,9,10,11,12,13,14,15,26,27,28,30)) else ""))
    for item in [x for x in later if x[0]<=time.time()]:
        later.remove(item); _t,q,sv=item; epochs[q]=epochs.get(q,0)+1
        ctl(q,"hello",save=sv,req=False,version="x"); ctl(q,"ready",save=sv,epoch="e%d-%d"%(q,epochs[q]),ran=False,view=dict({"money":1,"time":"x","objects":1,"sims":{"1":[0.0,0.0]}},**({"object_ids":[111,222]} if q==1 else {}),**({"stock_ids":stock_ids[q]} if q in stock_ids else {}))); log("-> %d ready (zone %s)"%(q,sv.get("zone")))
    if time.time()-last>5: last=time.time(); log('# %d kB, %d packets, %d pings'%(nbytes/1024,nframes,nping)); nping=nbytes=nframes=0
    with open(CMD,"rb") as f: f.seek(pos); new=f.read()
    pos+=len(new)
    for line in new.decode().splitlines():
        w=line.split()
        if not w: continue
        if w[0]=="watch": watch.add(int(w[1])); continue
        if w[0]=='cap': cap[0]=open(w[1],'wb') if w[1]!='off' else (cap[0].close() if cap[0] else None); continue
        if w[0]=='stats': log('stats %s'%sorted(cnt.items())); cnt.clear(); continue
        if w[0]=='unready': ctl(int(w[1]),"unready",reason="test"); ready.discard(int(w[1])); log("-> %s unready"%w[1]); continue
        if w[0]=='ready': later.append((time.time(),int(w[1]),dict(save))); continue   # ready again, a new activation
        if w[0]=='stockids':  # stockids <player> <ids, - for none>: the household inventory it reports when ready
            stock_ids[int(w[1])]=[] if w[2]=="-" else [int(x) for x in w[2].split(",")]; log("   %s reports stock %s"%(w[1],w[2])); continue
        if w[0]=='session':   # session <locked 0|1> <expected ids, - for none> <players still there, e.g. 1,2>
            names={1:"Anna",2:"Ben"}; exp=[] if w[2]=="-" else [int(x) for x in w[2].split(",")]
            there=[proto.PeerInfo(0,"Host")]+[proto.PeerInfo(int(x),names[int(x)]) for x in w[3].split(",") if x]
            s.sendall(proto.json_frame(proto.KIND_SESSION, proto.Session(proto.ROLE_HOST,0,there,locked=w[1]=="1",expected=exp).to_obj()))
            log("-> session locked=%s expected=%s players=%s"%(w[1],exp,w[3])); continue
        if w[1]=="drop":   # <player> drop <obj> x y z
            cmd(int(w[0]),wire.DROP_COMMAND,[wire.encode_drop(int(w[2]),[int(os.environ['HOME_ZONE']),0,1],[float(x) for x in w[3:6]]+[0.0,-0.382683,0.0,0.923880],0,None,0)]); continue
        if w[1]=="photo":  # <player> photo <sim> <jpeg files>: photos with these pictures
            args=["2,0,0,"+w[2]]
            for path in w[3:]:
                data=open(path,"rb").read(); n=photos.number_for(data,0x8800000000000001); ctl(int(w[0]),"photo",id=n,jpeg=base64.b64encode(data).decode())
                args.append("%d,%d,%d,0,0,0,,happy"%(n,photos.TYPE,photos.GROUP))
            cmd(int(w[0]),photos.COMMAND,args); continue
        if w[1].startswith('travel.'): cmd(int(w[0]),w[1],w[2:]); continue
        cmd(int(w[0]),w[1],[int(x) if x.lstrip("-").isdigit() else float(x) if x.replace(".","").replace("-","").isdigit() else x for x in w[2:]])
