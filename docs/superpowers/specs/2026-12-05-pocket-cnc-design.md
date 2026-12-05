# Pocket CNC: phone and tablet control for GRBL machines

Design, 2026-12-05. "Pocket CNC" is a working name; the real name is Mark's to choose.

This document covers the whole system in outline and stages 1 and 2 in detail. Later stages
get their own design when their turn comes. It is a separate project from SolidCraft and
from the earlier browser tools; it is filed here only so it is kept somewhere durable.

Tags used below: **[M]** Mark decided this in conversation. **[C]** my call, open to
correction. **[?]** not known yet.

## 1. Intent

Mark runs a DIY CNC router (Flexi-HAL, grblHAL) and a plasma table built on a Creality 10 W
laser engraver frame. Today a laptop with ioSender sits at the machine. He wants to stand at
a machine with an iPhone or iPad and do the whole job from it: jog, home, set zero, run
tests, send a program, press go, and watch the cut. Later the same app should also draw the
part, make the G-code and simulate the cut, so drawing to finished part is one app.

It has to work with any GRBL-type machine, not only his two, and it should be possible to
put it in the App Store once the proof of concept works the way he wants.

## 2. Goals, non-goals, anti-goals

### Goals (whole project)

- Works on iPhone and iPad. [M]
- Works with GRBL-type controllers in general: classic Grbl 1.1, grblHAL, FluidNC. [M]
- Three machine types: router, plasma, laser. [M]
- Jog, home, zero, tests, send, go, pause, resume, stop from the phone. [M]
- Live view of the cut as it happens. [M]
- Draw, optimise, make G-code and simulate in the same app (stage 4). [M]
- A bridge box at each machine connects the controller to the network. [M]
- Can be wrapped as an App Store app later without a rewrite. [M]
- Each machine has a profile; controls a machine lacks are hidden. Z control is a switch
  in the profile, with torch height control as a later third setting. [M]

### Non-goals (for stages 1 and 2)

- Drawing, CAM, cut simulation, 3D material removal (stages 3 and 4).
- Controlling the router. It stays on the laptop and ioSender until Mark has it dialed
  in (stage 5). [M]
- Probing cycles, tool-length measurement, tool-change flows (stage 5, router).
- Torch height control.
- An editor for controller settings. The console can still send `$n=value` by hand.
- Firmware flashing.
- Access from outside the local network.
- Bluetooth, and connecting to a controller without a box.
- More than one machine on one box.
- Router CAM's "Design from words" and sketch-from-photo features. They only work inside
  claude.ai and stay in the original Router CAM. [C]

### Anti-goals (it has failed if any of these is true, even if it works)

- Motion or torch fire can start from a screen showing stale data or a dropped connection.
- A running job dies because the phone locked, slept or left Wi-Fi.
- It needs the internet to run.
- Building it changed any earlier tool (Pocket Drafter, Router CAM, GRBL Plasma CAM, the
  demos) or the router's laptop setup. [M]
- The app presents itself as an emergency stop.

## 3. Constraints

- iOS cannot open USB serial ports, so the phone can never talk to a USB-only controller
  directly. Both of Mark's controllers are USB today.
- Only one program can hold a controller's USB port at a time. Box or ioSender, never both.
- A page served over HTTPS may not open a connection to a plain local device. The app is
  therefore served by the box itself over plain HTTP on the local network.
- Over plain HTTP, Safari offers no screen wake lock and no service worker. The app keeps
  the screen awake with the silent looping video workaround. The native shell (stage 6)
  uses the real setting.
- The Flexi-HAL's processor side is powered from its USB-C port. When the box takes over
  the router it must supply that 5 V.
- USB links can drop when a VFD spindle starts (recorded in Mark's Flexi-HAL notes). The
  box sits close to the controller on a short shielded lead; Ethernet through uFlexiNET
  is the fallback for the router.
- The earlier tools are plain JavaScript with no build step. Their code is copied in,
  never edited in place. [M]
- grblHAL and Grbl are GPL-licensed. Nothing is copied from their sources. The protocol
  is implemented from the public protocol documentation, and alarm and error wording is
  our own.

## 4. Approaches considered

**A. Web app served from the bridge box. Chosen. [M]**
The box holds the app; the phone opens it in Safari and adds it to the Home Screen.
Reuses the existing JavaScript tools almost as they are, needs no Mac, no App Store and
no yearly fee, and runs the same on iPhone, iPad and laptop. It only works on the box's
network and lives with Safari's limits.

**B. Native Swift app plus the bridge box. Not chosen.**
Best feel and App Store distribution from the start, but it needs a Mac with Xcode and a
paid developer account, and the drafting and CAM code would be rewritten in Swift or
embedded as web pages anyway.

**C. A now, wrapped in a thin native shell later. Chosen as the follow-on. [M]**
The web app from A goes inside a native wrapper for the App Store once the proof of
concept is right. Section 12 lists the rules that keep this cheap.

**D. Inside the SolidCraft fork (Rust). Parked. [M]**
Mark wants this kept for later.

Earlier decision this replaces: the Router Operator Screen design of 2026-11-26 kept
ioSender in charge and gave the iPad only Pause and Resume. Mark has agreed the box takes
over from ioSender eventually. That earlier screen is not built on or changed here.

## 5. Build order

Each stage is designed, planned and built on its own. [C]

1. **Box and control.** Connect, live status, jog, home, zero, alarms, tests, console.
2. **Run a job.** Load G-code, check it, go, pause, resume, stop. The job lives on the box.
3. **Live view.** Cut trail at kerf width for plasma and laser; 3D material removal for
   the router.
4. **Design to cut.** Pocket Drafter's drawing screen, one CAM engine with router, plasma
   and (new) laser output, simulation, send to the box.
5. **Router takeover.** Probing, tool length, tool changes, and a home for Cut Pilot.
6. **App Store wrap.**

Proving order for stages 1 and 2: the built-in simulated machine, then the grblHAL
simulator, then the plasma table with the torch's power off, then the plasma table live.
The router is not touched until stage 5.

## 6. The parts

```
 iPhone / iPad                 bridge box (one per machine)          machine
+----------------+   Wi-Fi   +-----------------------------+  USB  +------------+
|  app (Safari,  | <-------> |  box server                 | <---> | GRBL-type  |
|  Home Screen)  | HTTP + WS |   - serves the app          |       | controller |
+----------------+           |   - owns the serial port    |       +------------+
                             |   - stores and streams jobs |
                             |   - enforces safety rules   |
                             +-----------------------------+
```

Three bodies of code, all JavaScript: [C]

| Part | Runs on | Does |
|---|---|---|
| `core` | box and browser | GRBL protocol (parse status, replies, alarms), job streamer, G-code reader and checks, machine profiles, the simulated controller. No DOM, no Node-only calls. |
| `box` | the box (Node.js) | Serial port, HTTP for the app's files and uploads, one WebSocket per phone, job storage, pairing, control ownership, the jog deadman. |
| `app` | the phone's browser | Screens. Plain JavaScript modules, no framework, no build step, every library shipped with it. |

Why JavaScript on the box and not Python: the simulated controller and the G-code checks
must also run inside the app for stage 6's demo mode, and Router CAM's engine already runs
under Node. One language means that code is written once. [C]

Why the rules live on the box: the phone is the unreliable part. Whatever must hold when
the phone vanishes (stop jogging, keep the job going, refuse a second controller) is
enforced by the box, which is wired to the controller.

The app talks to the box through one small client module. That module also presents the
interface Router CAM's machine panel already expects (`available`, `state`, `cmd`, `jog`,
`tool`, `pause`, `resume`, `stop`, `preRun`, `run`), so in stages 4 and 5 the copied panel
attaches without changes to its logic. [C]

### The box

- A Raspberry Pi running Raspberry Pi OS Lite and Node.js. A Pi Zero 2 W is the least
  that will do; a Pi 4 or 5 is fine. Exact model is left to the builder and Mark's parts
  bin. [C]
- One box per machine, named after it (`plasma.local`, `router.local`). The phone finds
  it by that name. [C]
- It joins the shop Wi-Fi. Wi-Fi details are entered when the card is written. Running as
  its own hotspot for a shop with poor Wi-Fi is a later option, not built now. [C]
- The server starts at boot and reconnects to the controller by itself.
- Connection to the controller: USB serial first. A network address (Telnet or
  WebSocket) is also accepted, so controllers that already have Ethernet or Wi-Fi work
  through the same box. [C]

## 7. Machine profiles

A profile is a small saved record per machine. On first connection the box asks the
controller what it is (`$I`, `$$`, `$#`, `$G`) and fills in what it can; the person
corrects the rest. [C]

| Field | Values | Read from the controller? | Effect |
|---|---|---|---|
| Name | text | no | Shown everywhere. |
| Type | router, plasma, laser | laser mode setting hints at it | Picks wording, tests, checklist. |
| Z control | off, on (later: height control) | no | Off hides Z jog and Z zero, and the box refuses any program or command containing a Z word. [M] |
| Homing | off, on | yes (`$22`), can be overridden | Off hides Home. |
| Travel | X, Y, Z in mm | yes (`$130` to `$132`) | Bed outline, bounds checks. |
| Units shown | inch, mm | no | Display only. The wire is always mm. |
| Fire on / fire off | command text | no | Defaults by type. Plasma: `M3 S1000` and `M5`, as GRBL Plasma CAM writes today. |
| Test-fire length | seconds | no | Capped at 2 s. |
| Firmware | Grbl 1.1, grblHAL, FluidNC | yes | Picks optional extras. |
| Baud rate | number | no | 115200 unless told otherwise. |

Mark's plasma table: type plasma, Z control off (the Z axis is moved by hand), homing on
(limit switches are fitted). [M] Its controller board, firmware version and baud rate are
[?] and are read at the first connection.

## 8. Stage 1: box and control

### What the person can do

- Pick a machine and see whether it is connected, with its state in plain words and one
  colour: Ready, Moving, Running, Paused, Alarm, Homing, Checking, Lost connection.
- See position from part zero, with a switch to machine position; feed and speed.
- **Jog.** Two modes, chosen on the jog pad: [C]
  - *Hold:* the axis moves while the finger is down and stops when it lifts.
  - *Step:* one tap moves one chosen distance (0.1, 1, 10, 100 mm or the inch equivalents).
  - Three speeds. A Z column appears only when the profile has Z control on.
- **Home**, when the profile has homing.
- **Unlock** after an alarm, with the alarm explained in plain English first.
- **Set zero** here, for X, Y, Z (if on) or all; **Go to zero** for X and Y.
- **Tests:**
  - *Inputs:* live view of limit switches, probe and door, to check wiring by hand.
  - *Test fire:* a short pulse. Press and hold to arm, then it fires for the profile's
    test-fire length and turns itself off.
  - *Frame* and *Check* need a loaded program and arrive with stage 2.
- **Console:** type a command, see the raw conversation. For people who know GRBL.
- **Simulated machine:** always in the machine list, no hardware needed.

### The control screen (phone, portrait)

```
+--------------------------------------+
| Plasma table              ● READY    |   state colour fills this bar
+--------------------------------------+
|  X   12.250 in    Y    4.000 in      |   tap to switch part / machine
|  Feed 0           Torch OFF          |
+--------------------------------------+
|            [  Y+  ]                  |
|     [ X- ]        [ X+ ]    (Z+)     |   Z column only when Z control is on
|            [  Y-  ]         (Z-)     |
|  Mode: Hold | Step 0.1 1 10 100      |
|  Speed: Slow | Medium | Fast         |
+--------------------------------------+
|  [Home]  [Zero X] [Zero Y] [Zero all]|
|  [Go to zero]            [Unlock]    |
+--------------------------------------+
| Control | Tests | Jobs | Console     |
+--------------------------------------+
| ██████████████  STOP  ██████████████ |   on every screen
+--------------------------------------+
```

On an iPad in landscape the readout and the jog pad sit side by side. The look (colours,
type) follows the dark style of Mark's operator-screen mockup. [C]

### How it behaves

- **Status.** The box asks the controller for status five times a second when idle and
  ten when moving, and sends each report to every connected phone. A phone that has not
  heard for more than one second greys its numbers, shows their age, and disables every
  button except Stop.
- **Hold-jog deadman.** While a finger is down the app sends a "still held" message every
  100 ms. The box starts one long jog move, limited to the machine's travel when that is
  known, and cancels it the moment the finger lifts, the messages stop for 300 ms, or the
  phone's connection closes. The cancel goes down the wire, so a Wi-Fi drop stops the
  machine.
- **Stop** sends a feed hold, waits for motion to end, then resets the controller, which
  also turns the torch or spindle output off. If motion has not ended within two seconds
  it resets anyway and says position may be lost.
- **Test fire** is sent as one sequence the controller times itself (fire on, dwell, fire
  off), so the torch goes off even if the box or phone dies mid-pulse. A laser profile
  uses a low power the person has set, and the laser sequence must be proven on the
  simulator and then at minimum power before it is trusted.
- **Alarms and errors** are shown with our own plain-English wording, the code beside it,
  and what to do next. Unknown codes show the code and the controller's own text.

## 9. Stage 2: run a job

### What the person can do

- Send a G-code file to the box from the phone (the Files picker) and see the box's list
  of stored programs. Delete one.
- Open a program and see a top view: the path, the bed outline, part zero, and where the
  head is now.
- **Frame:** the head traces the program's outer rectangle with the torch or spindle off.
- **Check:** the controller reads the whole program in its check mode without moving, and
  any refused line is listed.
- **Go:** after the box's own checks pass and the checklist is ticked, press and hold.
- While running: line count, percent, time left, the current state, Pause, Resume, Stop.

### The box's own checks before Go

A failed check blocks Go and says why. [C]

- The controller is connected, idle, not in alarm, and homed if the profile has homing.
- The program fits inside the machine's travel from the current part zero, when travel
  is known.
- The program has no Z words if Z control is off.
- The program's units and distance mode are stated.
- For plasma and laser: fire-off appears after every fire-on, and no rapid move happens
  with fire on.
- This phone holds control (section 10).

### Checklist

A short tick-box list by machine type, editable in the profile. [C] Plasma starts as:
work clamp attached, air on, material clear of the path, nothing flammable near, eye
protection on. All boxes must be ticked for Go to arm.

### How it behaves

- **The box streams the job**, keeping the controller's buffer filled without overflowing
  it, using the buffer size the controller reports and falling back to one line at a time.
- **The job does not depend on the phone.** If the phone locks or drops off Wi-Fi the cut
  continues, and the phone picks up the live state when it returns. The profile has a
  switch to pause instead when the controlling phone has been gone for a set time;
  default is to continue. [C]
- **Any refused line stops the job:** feed hold, fire off, and the line is shown.
- **Pause** sends a feed hold. On plasma and laser profiles it also turns the fire output
  off once motion has stopped, because a held torch otherwise keeps burning in one spot.
- **Resume** continues from the hold. On plasma the torch must re-fire and pierce before
  moving on, and the cut at that spot will be poor. Whether this works acceptably on
  Mark's table is [?]; until it is proven there, plasma shows Resume with a warning and
  Stop as the recommended choice.
- **Stop** is as in stage 1 and ends the job.
- **Time left** comes from the program's feeds and distances. It is an estimate.

## 10. Safety rules

These are requirements, not suggestions. The box enforces each one that it can.

1. **Stop is on every screen**, always enabled, on every connected device. [M proposed
   and not objected to]
2. **Pause and Stop work from any paired device.** Everything that starts motion or fire
   needs control. [C]
3. **One device holds control at a time.** Others watch. Control is taken with a button;
   if another device holds it, that device must release it, or have been disconnected for
   30 seconds. Never during a running job, when only the holder or nobody has control. [C]
4. **Devices are paired once** with a code set when the box is set up. Unpaired devices
   get nothing, not even a view. [C]
5. **Continuous motion only while a finger is held.** Step moves are bounded by the chosen
   distance. [C; refines the earlier "jog only while held"]
6. **Go and test fire need press-and-hold**, about one second, never a tap.
7. **Nothing that moves or fires is offered on stale data** (older than one second).
8. **Local network only.** The box does not reach out to the internet and is not meant to
   be exposed to it.
9. **The app says plainly that it is not an emergency stop** and that a physical one that
   cuts power is required. It never says it is safe to reach in.
10. **The first live plasma test** comes only after the same steps have passed with the
    torch's power off.

## 11. What stages 1 and 2 reuse

Very little; these stages are mostly new code. Copied in, originals untouched:

- The 2D program reader and path trace from GRBL Plasma CAM, for the top view.
- Router CAM's G-code parser as the starting point for `core`'s reader, if it lifts out
  cleanly; otherwise a fresh one. Builder's choice.
- The look of the operator-screen mockup.

The large reuse (Pocket Drafter's drawing screen, Router CAM's engine and machine panel,
Plasma CAM's kerf and lead-in logic) happens in stages 3 to 5.

## 12. Rules that keep the App Store path open

- Every file the app needs ships with it. No fonts, scripts or libraries from the
  internet.
- Nothing that exists only inside claude.ai is used.
- The app reaches the box through one client module, so a native shell can swap how the
  connection is made without touching the screens.
- The simulated machine runs in the app itself, so the app is usable, and reviewable by
  Apple, without a box or a machine.
- `core` has no browser-only and no Node-only calls.

Known risks for stage 6, recorded now: Apple can reject apps that are only a wrapped web
page, and a native shell needs a Mac, Xcode and a paid developer account. Neither affects
stages 1 to 5.

## 13. Testing

- `core` is tested on its own with the built-in test runner: status and reply parsing for
  each firmware family, the streamer against a scripted controller (including refused
  lines and a full buffer), the checks, and the profile logic.
- The simulated controller is itself tested against recorded conversations from the
  grblHAL simulator, so the two agree.
- `box` is tested end to end against the simulated controller on a pretend serial port:
  deadman timing, control hand-over, a phone vanishing mid-job, pairing.
- The app is driven in a real browser at iPhone and iPad sizes against a box running the
  simulated machine.
- Then by hand, in this order: grblHAL simulator; plasma table, torch power off; plasma
  table live.

## 14. Left to the builder

- File layout, message formats, port numbers.
- The streaming method, as long as it never overflows the controller and handles a
  refused line as described.
- The Pi model and how the server is installed and kept running.
- The exact wording of alarms and errors.
- How the path top view is drawn.

## 15. Open questions

- **Where the code lives.** It cannot live in the SolidCraft repository (application code
  there is Rust only). It needs a repository of its own, which needs Mark's go-ahead.
- **The plasma table's controller:** board, firmware version, baud rate. Read at first
  connection.
- **How the torch is physically fired.** Recorded in Mark's vault, which could not be
  reached while writing this. It does not change the app; it matters for the safety notes.
- **Plasma pause and resume** behaviour on the real table.
- **Shop Wi-Fi reliability** at the machines.
- **The name.**
- **Cut Pilot's home** once the box replaces the laptop at the router (stage 5).
