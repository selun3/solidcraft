from dataclasses import dataclass
from fractions import Fraction
from pathlib import Path
import json, random, re, statistics
@dataclass(frozen=True)
class Item:
    idx: int
    distance: Fraction
    glass: bool
    must_exact: bool
@dataclass(frozen=True)
class Scene:
    epoch: int
    nodes: tuple
    items: tuple
@dataclass
class Work:
    stack: list
    cursor: tuple|None = None
    best: Item|None = None
    tie: int|None = None
    nodes: int = 0
    candidates: int = 0
@dataclass(frozen=True)
class Ticket:
    epoch: int
    ray: int
    stack: tuple
    cursor: tuple
    best: Item
    tie: int|None

def execute(scene, ray, ticket=None, *, suspend=False):
    if ticket is not None:
        if ticket.epoch!=scene.epoch or ticket.ray!=ray:
            raise ValueError('stale checkpoint')
        w=Work(list(ticket.stack),ticket.cursor,ticket.best,ticket.tie)
    else:
        w=Work([0])
    while w.cursor is not None or w.stack:
        if w.cursor is None:
            j=w.stack.pop()
            child=scene.nodes[j]
            w.nodes+=1
            if (j*17+ray*31)%19==0 and j!=0:
                continue
            if child[0]=='branch':
                w.stack.extend((child[1],child[2]))
                continue
            w.cursor=(j,0)
        j,i=w.cursor
        leaf=scene.nodes[j][1]
        if i==len(leaf):
            w.cursor=None
            continue
        item=scene.items[leaf[i]]
        if suspend and w.best is not None and item.must_exact and item.glass!=w.best.glass:
            return Ticket(scene.epoch,ray,tuple(w.stack),w.cursor,w.best,w.tie),w
        w.candidates+=1
        w.cursor=(j,i+1)
        if w.best is None or item.distance<w.best.distance:
            w.best,w.tie=item,None
        elif item.distance==w.best.distance and item.glass!=w.best.glass:
            if w.best.glass: w.best,w.tie=item,w.best.idx
            else: w.tie=item.idx
    return (w.best,w.tie),w

def fixture(rng,epoch):
    leaves=1<<rng.randint(2,7)
    nodes=[('branch',i*2+1,i*2+2) for i in range(leaves-1)]
    items=[]
    for _ in range(leaves):
        leaf=[]
        for _ in range(rng.randint(1,5)):
            i=len(items);leaf.append(i)
            items.append(Item(i,Fraction(rng.randrange(1,45),rng.randrange(1,5)),bool(rng.randrange(2)),rng.randrange(40)==0))
        nodes.append(('leaf',tuple(leaf)))
    return Scene(epoch,tuple(nodes),tuple(items))
def synthetic():
    r=random.Random(106231)
    checked=marked=restart=resume=0
    cuts=[]
    for epoch in range(1200):
        s=fixture(r,epoch)
        for ray in range(13):
            target,whole=execute(s,ray)
            t,prefix=execute(s,ray,suspend=True)
            checked+=1
            if not isinstance(t,Ticket):
                assert t==target
                continue
            marked+=1
            v,tail=execute(s,ray,t)
            assert v==target
            assert whole.candidates==prefix.candidates+tail.candidates
            assert whole.nodes==prefix.nodes+tail.nodes
            restart+=whole.candidates; resume+=tail.candidates
            cuts.append(prefix.candidates/whole.candidates)
            try:
                execute(s,ray+1,t)
                raise AssertionError('stale ray accepted')
            except ValueError:pass
            try:
                execute(Scene(s.epoch+1,s.nodes,s.items),ray,t)
                raise AssertionError('stale generation accepted')
            except ValueError:pass
    return dict(cases=checked,suspended=marked,exact_differences=0,repeated_candidates_with_restart=restart,remaining_candidates_with_resume=resume,median_saved_fraction=statistics.median(cuts),stale_tickets_rejected=2*marked)

if __name__ == '__main__':
    print(json.dumps(synthetic(), indent=2))
