# launcher of a host with two imitated players (1 and 2). Lines appended to CMD: "<player> <command> args..." 
# With "tables" as fourth argument the players keep the table of a real player's mod (testchannel.Shown: seeded with
# the host's world when they report ready, then fed by the stream) and answer the host's comparison from it, and a
# test tool may sign in beside the mod as at a real launcher (testchannel.py).
import base64,sys,os,time,struct,select,socket,threading,types; sys.path.insert(0,"mod/tools"); sys.dont_write_bytecode=True
import replay_host as rh
from sims4friends_mod import photos, proto, wire, pbwire as p, gamehooks, testchannel
port,token=proto.read_mod_config(sys.argv[1]); log=rh.Log(sys.argv[2],echo=False); CMD=sys.argv[3]; open(CMD,"w").close()
TABLES="tables" in sys.argv[4:]; tables={}; deaf=set(); silent=set(); tool=[None,None]; answers={}; nask=[0]; known_sims={}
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
s.sendall(proto.json_frame(proto.KIND_SESSION, proto.Session(proto.ROLE_HOST,0,[proto.PeerInfo(0,"Host"),proto.PeerInfo(1,"Anna"),proto.PeerInfo(2,"Ben")],test_channel=TABLES,simulated=True).to_obj()))
def ctl(pid,k,**f): s.sendall(proto.game_frame(pid,proto.CH_CONTROL,wire.encode_control(k,**f)))
asked={}
def cmd(pid,name,args):
    asked[pid]=time.time()
    seqs[pid]+=1; s.sendall(proto.game_frame(pid,proto.CH_COMMAND,wire.encode_command(seqs[pid],name,args))); log("-> %d %s %s"%(pid,name,args))
travelling={}; later=[]; epochs={}; stock_ids={}; import collections; cnt=collections.Counter(); cap=[None]
nping=nbytes=nframes=0; last=time.time(); rd=proto.FrameReader(); pos=0; ready=set()
def pump(wait=0.1):
    """Reads what the mod (and a test tool) sent. False when the mod is gone."""
    global nping,nbytes,nframes,save
    r,_,_=select.select([x for x in (s,ls,tool[0]) if x is not None],[],[],wait)
    if ls in r:      # a test tool signs in beside the mod, as at the real launcher (ipc.rs)
        c,_=ls.accept(); c.settimeout(5); reader=proto.FrameReader(); frames=[]
        try:
            while not frames: frames=list(reader.feed(c.recv(1<<16) or b"\0"*5))
        except Exception: frames=[(None,b"")]
        if TABLES and frames[0][0]==proto.KIND_TEST_HELLO and proto.parse_json(frames[0][1],"h").get("token")==token:
            if tool[0] is not None: tool[0].close()
            c.settimeout(None); tool[0]=c; tool[1]=reader
            for kind,payload in frames[1:]:      # its first request may come in one piece with the sign-in
                if kind==proto.KIND_TEST: s.sendall(proto.encode_frame(kind,payload))
        else: c.sendall(proto.json_frame(proto.KIND_REJECT,{"code":"bad_auth","message":"no test channel"})); c.close()
    if tool[0] is not None and tool[0] in r:
        try: data=tool[0].recv(1<<16)
        except OSError: data=b""
        if not data: tool[0].close(); tool[0]=None
        else:
            for kind,payload in tool[1].feed(data):
                if kind==proto.KIND_TEST: s.sendall(proto.encode_frame(kind,payload))
    if s in r:
        data=s.recv(1<<18); nbytes+=len(data)
        if not data: log("disconnected"); return False
        for kind,payload in rd.feed(data):
            if kind==proto.KIND_PING: s.sendall(proto.encode_frame(proto.KIND_PONG,payload)); nping+=1
            if kind==proto.KIND_TEST:
                a=proto.parse_json(payload,"Test")
                if str(a.get("id")).startswith("fh"): answers[a["id"]]=a
                elif tool[0] is not None: tool[0].sendall(proto.encode_frame(kind,payload))
            if kind!=proto.KIND_GAME: continue
            pid,ch,d=proto.parse_game(payload); d=bytes(d)
            if ch==proto.CH_CONTROL:
                m=wire.decode_control(d); log("<- %d control %s"%(pid,str(m)[:400]))
                if m["t"]=="look" and TABLES and pid not in silent:
                    rt=types.SimpleNamespace(client=types.SimpleNamespace(shown=tables.get(pid)),stats=collections.Counter())
                    out=wire.encode_control("seen",id=m.get("id"),**testchannel.seen(rt)); s.sendall(proto.game_frame(pid,proto.CH_CONTROL,out))
                    log("-> %d seen (%d bytes)"%(pid,len(out)))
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
                    if pid in tables and pid not in deaf: tables[pid].note(bytes(b))
                    for op,entry in p.view_update_operations(b):
                        t=p.operation_type(op); cnt[(pid,t)]+=1
                        if len(op)>5000: log('<- %d large op %d (%d bytes) %s'%(pid,t,len(op),tree(bytes(op))[:20000]))
                        if t in (168,169,170) or any(struct.pack("<Q",w) in op or p.write_varint(w) in bytes(entry) for w in watch): log("<- %d op %d (%d bytes)%s"%(pid,t,len(op),(" "+tree(bytes(op))[:3000]) if (t==16 or t not in (3,4,5,6,7,8,9,10,11,12,13,14,15,26,27,28,30)) else ""))
    return True
def ask(**request):
    """A request of our own to the mod -> its answer."""
    nask[0]+=1; key="fh%d"%nask[0]; s.sendall(proto.json_frame(proto.KIND_TEST,dict(request,id=key))); end=time.time()+10
    while key not in answers and time.time()<end and pump(): pass
    return answers.pop(key,{})
while pump():
    for item in [x for x in later if x[0]<=time.time()]:
        later.remove(item); _t,q,sv=item; epochs[q]=epochs.get(q,0)+1
        view=dict({"money":1,"time":"x","objects":1,"sims":{"1":[0.0,0.0]}},**({"object_ids":[111,222]} if q==1 else {}))
        if TABLES:   # a player with the same save: its own world is the host's of this moment
            view=dict((k,v) for k,v in ask(get="state").items() if k not in ("id","role","world","zone")); things=ask(get="objects").get("objects",[])
            hooks=types.SimpleNamespace(queues=lambda:{},objects_shown=lambda ids=view.pop("shown",()):ids,lend_things=lambda ids,things=things:[[t[0],t[1],0,[None,t[2]]] for t in things])
            if "sim_ids" in view: view["sim_ids"]=known_sims.setdefault(q,view["sim_ids"])   # its game loaded the save once
            tables[q]=testchannel.Shown(hooks,view); deaf.discard(q); log("   %d table: %d objects, %d with a place, money %s"%(q,len(tables[q].places),len(things),view.get("money")))
        ctl(q,"hello",save=sv,req=False,version="x"); ctl(q,"ready",save=sv,epoch="e%d-%d"%(q,epochs[q]),ran=False,view=dict(view,**({"stock_ids":stock_ids[q]} if q in stock_ids else {}))); log("-> %d ready (zone %s)"%(q,sv.get("zone")))
    if time.time()-last>5: last=time.time(); log('# %d kB, %d packets, %d pings'%(nbytes/1024,nframes,nping)); nping=nbytes=nframes=0
    with open(CMD,"rb") as f: f.seek(pos); new=f.read()
    pos+=len(new)
    for line in new.decode().splitlines():
        w=line.split()
        if not w: continue
        if w[0]=="watch": watch.add(int(w[1])); continue
        if w[0]=='cap': cap[0]=open(w[1],'wb') if w[1]!='off' else (cap[0].close() if cap[0] else None); continue
        if w[0]=='stats': log('stats %s'%sorted(cnt.items())); cnt.clear(); continue
        if w[0] in ('deaf','silent'):   # deaf|silent <player> [off]: its table does not follow the stream / it does not answer the comparison
            group=deaf if w[0]=='deaf' else silent; (group.discard if w[2:]==['off'] else group.add)(int(w[1])); log("   %s %s"%(w[0],' '.join(w[1:]))); continue
        if w[0]=='table':   # table <player> <object>: where the player's table has it
            log("   table %s %s %s"%(w[1],w[2],tables[int(w[1])].places.get(int(w[2]),"absent"))); continue
        if w[0]=='unready': ctl(int(w[1]),"unready",reason="test"); ready.discard(int(w[1])); log("-> %s unready"%w[1]); continue
        if w[0]=='ready': later.append((time.time(),int(w[1]),dict(save))); continue   # ready again, a new activation
        if w[0]=='stockids':  # stockids <player> <ids, - for none>: the household inventory it reports when ready
            stock_ids[int(w[1])]=[] if w[2]=="-" else [int(x) for x in w[2].split(",")]; log("   %s reports stock %s"%(w[1],w[2])); continue
        if w[0]=='session':   # session <locked 0|1> <expected ids, - for none> <players still there, e.g. 1,2>
            names={1:"Anna",2:"Ben"}; exp=[] if w[2]=="-" else [int(x) for x in w[2].split(",")]
            there=[proto.PeerInfo(0,"Host")]+[proto.PeerInfo(int(x),names[int(x)]) for x in w[3].split(",") if x]
            s.sendall(proto.json_frame(proto.KIND_SESSION, proto.Session(proto.ROLE_HOST,0,there,locked=w[1]=="1",expected=exp,test_channel=TABLES,simulated=True).to_obj()))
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
        if w[1]=="text": cmd(int(w[0]),w[2],w[3:]); continue   # <player> text <command> args: the arguments as text, as a real game sends them
        cmd(int(w[0]),w[1],[int(x) if x.lstrip("-").isdigit() else float(x) if x.replace(".","").replace("-","").isdigit() else x for x in w[2:]])
