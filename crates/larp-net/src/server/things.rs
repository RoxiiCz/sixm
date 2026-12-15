//! Owned by Hub, not a resource. Reloading scripts neither recreates nor
//! destroys player props. Every commit and its ordered sends share the hub lock.
use super::{Hub, Instant, BTreeMap, ServerMsg, dist};
use crate::proto::{ThingAction as Action, ThingMotion, Place, Prop, Slot, SmallThing};
use Place::{Attached, Loose};
pub(super) fn offer(enabled:bool, requested:Option<bool>)->Option<bool> {
    requested.filter(|v| enabled && *v)
}

#[test]
fn bilateral_only() {
    assert!(!super::ServerOptions::default().held);
    assert_eq!(offer(false,Some(true)),None);
    assert_eq!(offer(true,None),None);
    assert_eq!(offer(true,Some(false)),None);
    assert_eq!(offer(true,Some(true)),Some(true));
}
// None latches death. Only ordered Respawned restores Some(false); then
// require another admitted, alive sample before allowing actions.
pub(super) fn pose(gate:Option<bool>,alive:bool)->Option<bool> {
    if !alive && gate==Some(true) {None} else {gate.map(|_|alive)}
}
type Pos = [f32;3];
pub(super) type View = BTreeMap<u64,u64>;

#[derive(Default)]
pub(super) struct Ledger { last:u64, rows:BTreeMap<u64,Row> }
struct Row {
    item:SmallThing, zone:u32,
    // Keep loose charges across reconnects; never serialize the principal.
    debt:String, pilot:Option<u32>, dropped:Instant, sample:Instant,
}

fn valid(p:Pos)->bool { p.iter().all(|v| v.is_finite() && v.abs() <= 100_000.) }
fn age(now:Instant, then:Instant)->f32 { now.saturating_duration_since(then).as_secs_f32() }

impl Row {
    fn visible(&self, zone:u32, at:Option<Pos>)->bool {
        self.zone == zone && match self.item.place {
            Attached{..} => true,
            Loose{pos,..} => at.is_some_and(|p| dist(p,pos)<=64.),
        }
    }
    fn flight(&self, who:u32, rev:u64, at:Pos, next:Pos, now:Instant)->bool {
        let Loose{pos,moving:true,..}=self.item.place else { return false };
        self.pilot==Some(who) && self.item.rev==rev && valid(next)
            && age(now,self.dropped)<10. && age(now,self.sample)<1.
            && dist(at,next)<=20. && dist(pos,next)<=30.*age(now,self.sample)
    }
    fn settle(&mut self, pos:Pos) {
        self.pilot=None;
        self.item.rev+=1; // Drop reserves this increment.
        self.item.place=Loose{pos,moving:false,seq:0};
    }
}

impl Ledger {
    fn vacant(&self, who:u32, prop:Prop, slot:Slot)->bool {
        prop.bounded() && !self.rows.values().any(|r|
            r.item.place==(Attached{holder:who,slot}))
    }
    fn apply(&mut self, who:u32, key:&str, zone:u32, at:Pos, action:Action, now:Instant)->Option<()> {
        if !valid(at) { return None }
        match action {
            Action::Make{prop,slot} => {
                if self.rows.len()>=168 || !self.vacant(who,prop,slot) { return None }
                let id=self.last.checked_add(1)?;
                self.last=id;
                let item=SmallThing{id,rev:1,prop,place:Attached{holder:who,slot}};
                self.rows.insert(id,Row{item,zone,debt:String::new(),pilot:None,dropped:now,sample:now});
            }
            Action::Stow{id,rev} => {
                let r=self.rows.get(&id)?;
                // One's own, in the hand or let go of: it was used up or is gone.
                let own=match r.item.place {
                    Attached{holder,..} => holder==who,
                    Loose{..} => r.debt==key,
                };
                if r.zone!=zone || r.item.rev!=rev || !own {return None}
                self.rows.remove(&id);
            }
            Action::Take{id,rev,slot} => {
                let r=self.rows.get(&id)?;
                let Loose{pos,..}=r.item.place else {return None};
                if r.zone!=zone || r.item.rev!=rev || dist(at,pos)>2. || age(now,r.dropped)>=90.
                    || !self.vacant(who,r.item.prop,slot) {return None}
                let r=self.rows.get_mut(&id)?;
                r.item.rev=rev.checked_add(1)?;
                r.item.place=Attached{holder:who,slot};
                r.pilot=None;
                r.debt.clear();
            }
            Action::Drop{id,rev,pos} => {
                if !valid(pos) || dist(at,pos)>2. || rev>u64::MAX-2
                    || self.rows.values().filter(|r| r.debt==key && matches!(r.item.place,Loose{..})).count()>=4 {return None}
                let r=self.rows.get_mut(&id)?;
                if r.zone!=zone || r.item.rev!=rev || !matches!(r.item.place,Attached{holder,..} if holder==who) {return None}
                r.item.rev+=1;
                r.item.place=Loose{pos,moving:true,seq:0};
                r.pilot=Some(who);
                r.debt=key.to_owned();
                r.dropped=now;
                r.sample=now;
            }
            Action::Rest{id,rev,pos} => {
                let r=self.rows.get_mut(&id)?;
                if r.zone!=zone || !r.flight(who,rev,at,pos,now) { return None }
                r.settle(pos);
            }
        }
        Some(())
    }
    fn sweep(&mut self, leaving:Option<u32>, now:Instant)->bool {
        let mut changed=false;
        self.rows.retain(|_,r| {
            let keep=match r.item.place {
                Attached{holder,..} => Some(holder)!=leaving,
                Loose{pos,moving,..} => {
                    if moving && (r.pilot==leaving || age(now,r.sample)>=1. || age(now,r.dropped)>=10.) {
                        r.settle(pos);
                        changed=true;
                    }
                    age(now,r.dropped)<90.
                }
            };
            changed |= !keep;
            keep
        });
        changed
    }
    fn sync(&self, view:Option<&mut View>, zone:u32, at:Option<Pos>, mut send:impl FnMut(ServerMsg)) {
        let Some(view)=view else {return};
        view.retain(|id,rev| {
            let keep=self.rows.get(id).is_some_and(|r|r.visible(zone,at));
            if !keep { send(ServerMsg::ThingGone{id:*id,rev:*rev}); }
            keep
        });
        for r in self.rows.values().filter(|r| r.visible(zone,at)) {
            let item=r.item;
            if view.get(&item.id)!=Some(&item.rev) {
                view.insert(item.id,item.rev);
                send(ServerMsg::Thing{item});
            }
        }
    }
}

impl Hub {
    pub(super) fn sync_things(&mut self) {
        self.things.sweep(None,Instant::now());
        for p in self.peers.values_mut() {
            if !p.announced || !p.alive || p.things_ready!=Some(true) {
                if let Some(view)=p.things.as_mut() {
                    for (id,rev) in std::mem::take(view) {
                        let _=p.tx.send(ServerMsg::ThingGone{id,rev});
                    }
                }
                continue;
            }
            self.things.sync(p.things.as_mut(),p.zone,p.raw_pose.map(|v|v.0),|m|{let _=p.tx.send(m);});
        }
    }
    pub(super) fn retire_things(&mut self,id:u32) {
        if self.things.sweep(Some(id),Instant::now()) { self.sync_things(); }
    }
    pub(super) fn reset_things(&mut self,id:u32,session:u64,respawn:bool)->bool {
        let Some(p)=self.peers.get_mut(&id).filter(|p|p.session==session) else {return false};
        if p.things.is_some() {
            p.things_ready=respawn.then_some(false);
            self.retire_things(id);
        }
        true
    }
    fn actor(&self,id:u32,session:u64)->Option<(u32,Pos)> {
        let p=self.peers.get(&id)?;
        p.things.as_ref()?;
        let (at,t)=p.raw_pose?;
        (p.session==session && p.announced && p.things_ready==Some(true) && p.alive && valid(at)
            && t.elapsed().as_secs_f32()<=2.).then_some((p.zone,at))
    }
    pub(super) fn thing_action(&mut self,id:u32,session:u64,a:Action) {
        let Some((zone,at))=self.actor(id,session) else {return};
        if matches!(a,Action::Take{..}) && !self.peers[&id].on_foot {return}
        if self.things.apply(id,&self.peers[&id].info.key,zone,at,a,Instant::now()).is_some() {
            self.sync_things();
        }
    }
    pub(super) fn thing_motion(&mut self,id:u32,session:u64,m:ThingMotion) {
        let Some((zone,at))=self.actor(id,session) else {return};
        let Some(r)=self.things.rows.get_mut(&m.id) else {return};
        let now=Instant::now();
        let Loose{seq,..}=r.item.place else {return};
        if r.zone!=zone || seq>=m.seq || !r.flight(id,m.rev,at,m.pos,now) {return}
        r.item.place=Loose{pos:m.pos,moving:true,seq:m.seq};
        r.sample=now;
        let mut buf=b"TH1:".to_vec();
        if serde_json::to_writer(&mut buf,&m).is_err() {return}
        let packet=bytes::Bytes::from(buf);
        for p in self.peers.values() {
            if p.announced && p.alive && p.things_ready==Some(true) && p.things.as_ref().and_then(|v|v.get(&m.id))==Some(&m.rev)
                && r.visible(p.zone,p.raw_pose.map(|v|v.0)) {
                let _=p.conn.send_datagram(packet.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{Bundle, hub, Duration};
    use Action::*;
    use Slot::*;

    const O:Pos=[0.;3];
    const PROP:Prop=Prop{model:1<<55,bone:3,offset:None,rotation:None};
    const RIGHT:Action=Make{prop:PROP,slot:Right};
    const HAND:Action=Make{prop:PROP,slot:Left};
    const DROP:Action=Drop{id:1,rev:1,pos:O};

    #[test]
    fn only_who_let_go_may_say_its_gone() {
        let mut l=Ledger::default();
        let t=Instant::now();
        assert!(l.apply(1,"a",0,O,RIGHT,t).is_some());
        assert!(l.apply(1,"a",0,O,DROP,t).is_some());
        assert!(l.apply(2,"b",0,O,Stow{id:1,rev:2},t).is_none());
        assert!(l.apply(1,"a",0,O,Stow{id:1,rev:1},t).is_none());
        assert!(l.apply(1,"a",0,O,Stow{id:1,rev:2},t).is_some());
        assert!(l.rows.is_empty());
    }
    #[test]
    fn death_waits_for_respawn_then_pose() {
        let dead=pose(Some(true),false);
        assert_eq!(pose(dead,true),None);
        assert_eq!(pose(Some(false),false),Some(false));
        assert_eq!(pose(Some(false),true),Some(true));
    }
    #[test]
    fn cosmetic_limits_and_stow() {
        let mut l=Ledger::default();
        let t=Instant::now();
        for prop in [
            Prop{model:0,..PROP}, Prop{bone:4096,..PROP},
            Prop{offset:Some([0.4,0.4,0.]),..PROP},
            Prop{offset:Some([f32::NAN;3]),..PROP},
            Prop{rotation:Some([f32::INFINITY;3]),..PROP},
        ] {
            assert!(l.apply(1,"a",0,O,Make{prop,slot:Left},t).is_none());
        }
        let prop=Prop{offset:Some([0.5,0.,0.]),..PROP};
        l.apply(1,"a",0,O,Make{prop,slot:Left},t).unwrap();
        let stow=Stow{id:1,rev:1};
        assert!(l.apply(2,"b",0,O,stow,t).is_none());
        assert!(l.apply(1,"a",1,O,stow,t).is_none());
        assert!(l.apply(1,"a",0,O,Stow{id:1,rev:2},t).is_none());
        l.apply(1,"a",0,O,stow,t).unwrap();
        assert!(l.rows.is_empty());
    }
    #[test]
    fn wire_offer_is_optional() {
        use crate::proto::ClientMsg;
        let old=r#"{"t":"hello","name":"a","key":"b","version":11}"#;
        let mut msg:ClientMsg=serde_json::from_str(old).unwrap();
        let mut legacy=serde_json::to_value(&msg).unwrap();
        assert!(legacy.get("held_v2").is_none());
        legacy["things"]=serde_json::json!(true);
        assert!(matches!(serde_json::from_value::<ClientMsg>(legacy).unwrap(),
            ClientMsg::Hello{things:None,..}));
        let ClientMsg::Hello{ref mut things,..}=msg else {panic!()};
        *things=Some(true);
        let new=serde_json::to_value(msg).unwrap();
        assert_eq!(new["held_v2"],true);
        assert!(new.get("things").is_none());
        let m=ClientMsg::Things{action:DROP};
        let wire=serde_json::to_vec(&m).unwrap();
        assert_eq!(serde_json::from_slice::<ClientMsg>(&wire).unwrap(),m);
    }

    #[test]
    fn competing_claims_and_leave() {
        let mut l=Ledger::default();
        let t=Instant::now();
        for (i,a) in [(1,RIGHT),(1,DROP),(3,HAND)] {
            l.apply(i,"a",0,O,a,t).unwrap();
        }
        let take=Take{id:1,rev:2,slot:Right};
        assert!(l.apply(2,"b",1,O,take,t).is_none());
        assert!(l.apply(2,"b",0,[2.01,0.,0.],take,t).is_none());
        // Both arrive against rev 2. Hub serializes them, winner first.
        l.apply(2,"b",0,[2.,0.,0.],take,t).unwrap();
        assert!(l.apply(3,"c",0,O,take,t).is_none());
        assert_eq!(l.rows[&1].item.place,Attached{holder:2,slot:Right});
        assert_eq!(l.rows[&2].item.place,Attached{holder:3,slot:Left});
        assert!(l.sweep(Some(2),t));
        assert!(!l.rows.contains_key(&1));
        assert!(l.rows.contains_key(&2));
    }

    #[test]
    fn legacy_late_join_and_zone_change() {
        let mut l=Ledger::default();
        let t=Instant::now();
        let mut v=View::new();
        l.apply(1,"a",0,O,RIGHT,t).unwrap();
        l.sync(Some(&mut v),0,Some(O),|_|{});
        l.apply(1,"a",0,O,DROP,t).unwrap();
        let mut msgs=Vec::new();
        l.sync(Some(&mut v),0,Some(O),|m|msgs.push(m));
        assert!(matches!(msgs.as_slice(),[ServerMsg::Thing{item}] if matches!(item.place,Loose{..})));
        l.apply(1,"a",0,O,HAND,t).unwrap();
        l.sync(None,0,Some(O),|_|panic!("legacy"));
        let mut join=View::new();
        l.sync(Some(&mut join),0,None,|_|{});
        assert_eq!(join,View::from([(2,1)]));
        l.sync(Some(&mut join),0,Some(O),|_|{});
        assert_eq!(join,View::from([(1,2),(2,1)]));
        l.sync(Some(&mut join),1,Some(O),|m|assert!(matches!(m,ServerMsg::ThingGone{..})));
        assert!(join.is_empty());
        l.sweep(Some(1),t);
        assert_eq!(l.rows[&1].item.place,Loose{pos:O,moving:false,seq:0});
    }

    #[test]
    fn full_slots_debt_global_and_expiry() {
        let mut l=Ledger::default();
        let t=Instant::now();
        for i in 1..=24 {
            let key=i.to_string();
            for _ in 0..4 {
                l.apply(i,&key,0,O,HAND,t).unwrap();
                l.apply(i,&key,0,O,Drop{id:l.last,rev:1,pos:O},t).unwrap();
            }
            for a in [RIGHT,HAND] {
                l.apply(i,&key,0,O,a,t).unwrap();
                assert!(l.apply(i,&key,0,O,a,t).is_none());
            }
            assert!(l.apply(i,&key,0,O,Drop{id:l.last,rev:1,pos:O},t).is_none());
        }
        assert_eq!(l.rows.len(),144);
        for i in 25..=36 {
            for a in [RIGHT,HAND] {l.apply(i,"b",0,O,a,t).unwrap();}
        }
        assert_eq!(l.rows.len(),168);
        assert!(l.apply(37,"b",0,O,HAND,t).is_none());
        l.sweep(None,t+Duration::from_secs(90));
        assert_eq!(l.rows.len(),72);
    }

    #[test]
    fn rest_checks_motion_and_revision() {
        let mut l=Ledger::default();
        let t=Instant::now();
        for a in [RIGHT,DROP] {l.apply(1,"a",0,O,a,t).unwrap();}
        let later=t+Duration::from_millis(100);
        for x in [f32::NAN,3.1] {
            assert!(l.apply(1,"a",0,O,Rest{id:1,rev:2,pos:[x,0.,0.]},later).is_none());
        }
        let rest=Rest{id:1,rev:2,pos:[2.,0.,0.]};
        l.apply(1,"a",0,O,rest,later).unwrap();
        assert!(l.apply(1,"a",0,O,rest,later).is_none());
    }

    #[test]
    fn resource_restart_keeps_player_ledger() {
        let rt=tokio::runtime::Runtime::new().unwrap();
        let server=rt.block_on(crate::server::start(crate::server::ServerOptions {
            bind:"127.0.0.1:0".parse().unwrap(),..Default::default()
        },|_|{})).unwrap();
        let handle=server.handle();
        let b=Bundle::new("demo",vec![],Default::default());
        handle.start_resource(b.clone());
        hub(&handle.hub).things.apply(1,"a",0,O,RIGHT,Instant::now()).unwrap();
        handle.stop_resource("demo");
        handle.start_resource(b);
        assert_eq!(hub(&handle.hub).things.rows[&1].item.rev,1);
    }
}
