"""Talks to Cowriter through a real ibus-daemon, like a GNOME app would."""
import time, sys
import gi
gi.require_version('IBus','1.0')
from gi.repository import IBus, GLib
IBus.init()
bus=IBus.Bus()
assert bus.is_connected(), "no bus"
ctx=bus.create_input_context("cowriter-test")
events=[]
ctx.connect('update-preedit-text', lambda c,t,pos,vis: events.append(('preedit', t.get_text(), vis)))
ctx.connect('commit-text', lambda c,t: events.append(('commit', t.get_text())))
ctx.connect('show-preedit-text', lambda c: events.append(('show',)))
ctx.connect('hide-preedit-text', lambda c: events.append(('hide',)))
caps=IBus.Capabilite.PREEDIT_TEXT|IBus.Capabilite.SURROUNDING_TEXT|IBus.Capabilite.FOCUS
ctx.set_capabilities(caps)
ctx.focus_in()
bus.set_global_engine("cowriter")  # what GNOME Shell does
def pump(sec):
    end=time.time()+sec
    while time.time()<end:
        GLib.MainContext.default().iteration(False); time.sleep(0.005)
# IBus starts the engine process on first use; give it time on slow machines.
for _ in range(30):
    pump(0.5)
    e = ctx.get_engine()
    if e and e.get_name() == "cowriter":
        break
    bus.set_global_engine("cowriter")  # what GNOME Shell does
if not (ctx.get_engine() and ctx.get_engine().get_name() == "cowriter"):
    print("engines IBus knows:", [e.get_name() for e in bus.list_engines()][:10], "...")
    print("cowriter known:", bus.get_engines_by_names(["cowriter"]))
    print("context engine:", ctx.get_engine() and ctx.get_engine().get_name())
    print("global engine:", bus.get_global_engine() and bus.get_global_engine().get_name())
assert ctx.get_engine() and ctx.get_engine().get_name() == "cowriter", "engine not selected"
text=""
def surround():
    ctx.set_surrounding_text(IBus.Text.new_from_string(text), len(text), len(text))
surround()
pump(3.0)  # model warm up
for ch in "Say hello ":
    handled=ctx.process_key_event(ord(ch) if ch!=" " else 0x20,0,0)
    if not handled: text+=ch
    surround(); pump(0.05)
pump(0.5)
print("after typing:", events[-3:])
assert ("preedit", "world, how are you today", True) in events, "no inline suggestion"
events.clear()
handled=ctx.process_key_event(0xff09,0,0); ctx.process_key_event(0xff09,0,1<<30)
pump(0.3)
print("tab handled:", handled, events)
assert handled and ("commit", "world,") in events, "Tab did not accept a word"
commits=[e[1] for e in events if e[0]=='commit']
text+="".join(commits); pump(0.4)
assert events[-1] == ("preedit", " how are you today", True), "rest of suggestion not shown"
events.clear()
ctx.set_content_type(8,0)  # password
text="secret "
surround(); pump(0.2)
for ch in "pass ":
    ctx.process_key_event(ord(ch),0,0); text+=ch; surround(); pump(0.05)
pump(0.5)
assert not [e for e in events if e[0] == "preedit" and e[2]], "suggested in a password field"
print("IBus engine test passed")
