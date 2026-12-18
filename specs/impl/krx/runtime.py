"""What a package *is* at run time — the layer above "this file contains bytes".

kern has six extensions (`.krx`, `.app`, `.svc`, `.dmn`, `.drv`, `.mod`) and,
inside the format, exactly two kinds of thing: `app_type 0` (native) and
`app_type 1` (paged). The extension is the only place the *role* of a package
lives, which means the loader cannot know that it is about to start a daemon, a
service, a driver or a one-shot tool — and every one of those needs a different
startup contract, a different lifetime, a different capability posture and a
different failure rule. A format that cannot say "this is a daemon, it may be
started before the UI and must keep running" has pushed that knowledge into a
filename.

The same gap exists for the *interface* half. kern's service registry is real
and well built (`proc/service_registry.rs`, `proc/lease.rs`: `interface_id`,
`abi_version`, `vtable_ptr`, `pinned`; clients reach a provider through the
`SVC_RES` service call), but a package does not
declare what interfaces it publishes or consumes — a daemon publishes itself at
run time by calling in, so nothing can be checked before it runs, nothing can be
topologically ordered at boot, and a missing provider is discovered by a null
vtable rather than by an install-time refusal.

This module is the format's answer, and it is deliberately *smaller* than a
process model. It defines:

  * **ten runtime roles**, one byte, each with a lifetime, a start deadline, a
    restart policy and a failure rule (§5 of the spec);
  * **an interface record**: `(interface_id, abi major.minor, direction, flags)`,
    so publishing and consuming are *declared* and can be checked, ordered and
    refused before dispatch;
  * **a startup contract**: what the package needs at start (bytes of stack, ms
    of deadline, whether it may block the boot path) and what it promises;
  * **the admission algorithm**: a dependency graph over declared interfaces,
    ordered by role and depth, with the three refusals a boot loader must not get
    wrong (missing provider, cycle, ABI mismatch).

The design rule throughout: nothing here duplicates the ABI's capability bits.
A capability says *what an app may do*; a role says *when it must run*; an
interface says *who else depends on it*. Three questions, three fields, no
overlap — an overlap would be two places to change and one of them would rot.
"""

from collections import defaultdict

# --------------------------------------------------------------------------
# runtime roles: ten, one byte, each a different contract
# --------------------------------------------------------------------------

(R_TOOL, R_APP, R_DAEMON, R_SERVICE, R_DRIVER, R_MIDDLEWARE,
 R_ORCHESTRATOR, R_AGENT, R_JOB, R_EXTENSION) = range(10)

ROLES = [
    # name, lifetime, start deadline, restart, may block boot, what it is
    ("tool", "one-shot", 0, "never", False,
     "runs, prints or writes, exits; nothing holds a handle to it"),
    ("app", "foreground", 0, "user", False,
     "the UI: owns a canvas while it is on screen, may be suspended at any point"),
    ("daemon", "resident", 200, "always", False,
     "no UI, started at boot, expected to outlive every app that uses it"),
    ("service", "on-demand", 50, "on-demand", False,
     "publishes interfaces; started when the first client binds, stopped after the last"),
    ("driver", "resident", 100, "always", True,
     "owns a device window or an IRQ; binds before anything that could touch the device"),
    ("middleware", "on-demand", 100, "on-demand", False,
     "sits between clients and services: transforms, buffers, multiplexes"),
    ("orchestrator", "resident", 500, "always", False,
     "starts and supervises other roles; the only role allowed to bind a supervisor capability"),
    ("agent", "opportunistic", 0, "never", False,
     "background work with no deadline: a job that yields, a crawler, a logger flush"),
    ("job", "scheduled", 0, "retry", False,
     "one unit of work with a declared budget, run by an orchestrator or the kernel"),
    ("extension", "load-on-bind", 0, "never", False,
     "adds behaviour to another package's hook points; never runs on its own"),
]

ROLE_NAME = [r[0] for r in ROLES]
ROLE_LIFETIME = [r[1] for r in ROLES]
ROLE_DEADLINE_MS = [r[2] for r in ROLES]
ROLE_RESTART = [r[3] for r in ROLES]
ROLE_BLOCKS_BOOT = [r[4] for r in ROLES]
ROLE_SUMMARY = [r[5] for r in ROLES]

# the order a boot path must start them in, and it is not the numeric order:
# a driver's device must exist before a daemon that reads it; an orchestrator
# must be up before the services it supervises; a tool needs nothing at boot.
BOOT_ORDER = [R_DRIVER, R_MIDDLEWARE, R_SERVICE, R_DAEMON, R_ORCHESTRATOR,
              R_JOB, R_APP, R_TOOL, R_EXTENSION, R_AGENT]

# roles that may be started before the UI and must not be stopped by it
RESIDENT = [r for r in range(len(ROLES)) if ROLE_LIFETIME[r] in ("resident",)]

# roles that never run without something else starting or binding them
BOUND_ONLY = [R_SERVICE, R_EXTENSION, R_APP]


class RoleError(Exception):
    pass


def role_ok(role):
    return 0 <= role < len(ROLES)


# --------------------------------------------------------------------------
# interfaces: declared, so they can be checked before dispatch
# --------------------------------------------------------------------------

# direction is two bits, not a bool: a package can both publish and consume the
# same interface (a proxy), and that is a different object from either one alone
D_PUBLISH, D_CONSUME, D_BOTH = 1, 2, 3

# flags: what a consumer is allowed to assume, and what a provider promises
I_OPTIONAL = 1     # the consumer can run without it (the provider is a bonus)
I_FALLBACK = 2     # the consumer brings its own implementation
I_PRIVATE = 4      # the interface is visible only inside this package's family
I_CRITICAL = 8     # the consumer must not start without it, even at boot

INTERFACE_ID_MAX = 0xFFFF
# 0x0001..0x000D are the kernel's primitives and 0x0100+ is the dynamic range,
# exactly as kern's registry numbers them: renumbering would make every existing
# vtable pointer mean something else
KERNEL_INTERFACES = range(0x0001, 0x000E)
DYNAMIC_LO = 0x0100
RESERVED_LO, RESERVED_HI = 0x000E, 0x00FF


class InterfaceError(Exception):
    pass


class Iface:
    __slots__ = ("id", "major", "minor", "direction", "flags")

    def __init__(self, id, major=1, minor=0, direction=D_CONSUME, flags=0):
        if not 0 < id <= INTERFACE_ID_MAX:
            raise InterfaceError(f"interface id {id} is not 1..{INTERFACE_ID_MAX}")
        if RESERVED_LO <= id <= RESERVED_HI:
            # the reserved band stays reserved so a future kernel primitive does
            # not collide with a package that already claimed the number
            raise InterfaceError(f"interface id {id} is in the kernel's reserved band")
        if not 0 <= major <= 0xFF or not 0 <= minor <= 0xFF:
            raise InterfaceError(f"version {major}.{minor} does not fit two bytes")
        if direction not in (D_PUBLISH, D_CONSUME, D_BOTH):
            raise InterfaceError(f"direction {direction} is not one of three")
        if flags & ~0x0F:
            raise InterfaceError(f"flags {flags:#x} has bits outside 0x0F")
        if direction == D_PUBLISH and flags & (I_FALLBACK | I_CRITICAL):
            raise InterfaceError("a publisher cannot be a fallback or critical consumer")
        self.id, self.major, self.minor = id, major, minor
        self.direction, self.flags = direction, flags

    @property
    def publishes(self):
        return bool(self.direction & D_PUBLISH)

    @property
    def consumes(self):
        return bool(self.direction & D_CONSUME)

    @property
    def optional(self):
        return bool(self.flags & I_OPTIONAL)

    @property
    def critical(self):
        return bool(self.flags & I_CRITICAL)

    def compatible(self, other):
        """Same interface, and a version the consumer can bind.

        Minor is forward-compatible: a provider at 1.3 satisfies a consumer at
        1.0, because a minor bump is a promise of additive change. Major is not:
        a provider at 2.x does not satisfy a consumer at 1.x, and *saying so* is
        the point — the alternative is a vtable whose first field is read with the
        wrong layout, which is the failure mode this field exists to prevent.
        """
        if self.id != other.id:
            return False
        if self.major != other.major:
            return False
        return other.minor <= self.minor if self.publishes else True

    def pack(self):
        return bytes((self.id & 0xFF, self.id >> 8, self.major, self.minor,
                      self.direction | (self.flags << 2)))

    @classmethod
    def unpack(cls, b):
        if len(b) != 5:
            raise InterfaceError(f"interface record is {len(b)} B, not 5")
        d = b[4] & 0x03
        f = b[4] >> 2
        return cls(b[0] | (b[1] << 8), b[2], b[3], d, f)

    def __repr__(self):
        return (f"Iface(0x{self.id:04X} v{self.major}.{self.minor} "
                f"{'P' if self.publishes else ''}{'C' if self.consumes else ''}"
                f"{' opt' if self.optional else ''}{' crit' if self.critical else ''})")


# --------------------------------------------------------------------------
# the startup contract
# --------------------------------------------------------------------------

class Startup:
    """What a package needs before its first instruction, and what it promises.

    This is the field set that makes a daemon different from a tool in a way a
    loader can act on. It is deliberately not a scheduler: it says the *contract*,
    and the kernel is free to meet it however it likes. Five numbers and two
    flags, which is what fits in a header without becoming a second ABI.
    """

    __slots__ = ("stack", "budget_ms", "interfaces", "role", "flags")

    S_MAY_BLOCK_BOOT = 1       # this package may extend the boot path
    S_YIELDABLE = 2            # it can be suspended at any instruction boundary
    S_IDEMPOTENT_START = 4     # starting twice is not an error
    S_NO_RESTART_ON_FAULT = 8  # a fault is terminal; do not relaunch

    def __init__(self, role, stack=512, budget_ms=0, interfaces=(), flags=0):
        if not role_ok(role):
            raise RoleError(f"role {role} is not one of {len(ROLES)}")
        if stack % 8:
            raise RoleError(f"stack {stack} is not 8-aligned (AAPCS requires it)")
        if not 0 <= stack <= 0xFFFF:
            raise RoleError(f"stack {stack} does not fit u16")
        if not 0 <= budget_ms <= 0xFFFF:
            raise RoleError(f"budget {budget_ms} does not fit u16")
        if flags & ~0x0F:
            raise RoleError(f"flags {flags:#x} has bits outside 0x0F")
        if ROLE_BLOCKS_BOOT[role] and not flags & self.S_MAY_BLOCK_BOOT:
            raise RoleError(f"role {ROLE_NAME[role]} must declare S_MAY_BLOCK_BOOT")
        self.role, self.stack, self.budget_ms = role, stack, budget_ms
        self.interfaces = list(interfaces)
        self.flags = flags
        # the two role rules are enforced at construction, not in a later
        # `validate()` someone has to remember: a tool that publishes and an
        # extension that publishes are contracts that cannot be honoured, and a
        # contract that cannot be honoured is refused where it is declared
        pubs = [i for i in self.interfaces if i.publishes]
        if role == R_EXTENSION and pubs:
            raise RoleError("an extension adds behaviour to hooks; it publishes nothing")
        if role == R_TOOL and pubs:
            raise RoleError("a one-shot tool publishes nothing: it exits")

    # -- checks ------------------------------------------------------------
    def validate(self):
        seen = set()
        for i in self.interfaces:
            if (i.id, i.direction) in seen:
                raise InterfaceError(f"interface 0x{i.id:04X} declared twice")
            seen.add((i.id, i.direction))
        pubs = self.publishes()
        if len(pubs) > 32:
            raise InterfaceError(f"{len(pubs)} published interfaces exceeds 32")
        return self

    def publishes(self):
        return [i for i in self.interfaces if i.publishes]

    def consumes(self):
        return [i for i in self.interfaces if i.consumes]

    def critical(self):
        return [i for i in self.consumes() if i.critical]

    def as_dict(self):
        return dict(role=ROLE_NAME[self.role], stack=self.stack,
                    budget_ms=self.budget_ms, blocks_boot=bool(self.flags & self.S_MAY_BLOCK_BOOT),
                    yieldable=bool(self.flags & self.S_YIELDABLE),
                    publishes=[f"0x{i.id:04X}" for i in self.publishes()],
                    consumes=[f"0x{i.id:04X}" for i in self.consumes()])


# --------------------------------------------------------------------------
# admission: order the boot, refuse what cannot boot
# --------------------------------------------------------------------------

class Refusal:
    """A package that must not start, and the repair it names."""

    __slots__ = ("handle", "reason", "detail")

    def __init__(self, handle, reason, detail):
        self.handle, self.reason, self.detail = handle, reason, detail

    def __repr__(self):
        return f"{self.handle}: {self.reason} — {self.detail}"


def declared_publishers(pkgs):
    """`{interface_id: handle}`, the highest provider winning at equal version."""
    out = {}
    for h, st in pkgs.items():
        for i in st.publishes():
            if i.id not in out or st.role == R_DRIVER:
                out[i.id] = h
    return out


def order(pkgs):
    """A start order: **dependencies first**, then role rank, then handle.

    The primary key is dependency depth, not the role. That is a correction, and
    the twelve-package set found it: `dsp` is a `service` and `audio` is a
    `daemon`, and a pure role order starts the service *before* the daemon it
    critically consumes — a legal-looking, self-consistent, wrong plan. A role
    order is a policy about *urgency*; a dependency is a fact about
    *possibility*, and a fact outranks a policy.

    Within one depth the role rank decides, so a driver that everything else is
    independent of still starts before an app that is independent of everything,
    and the third key makes the order total: two loaders given the same set
    produce the same order, which is what makes a boot log comparable.
    """
    providers = declared_publishers(pkgs)
    depth = {}

    def d(h, seen=()):
        if h in depth:
            return depth[h]
        if h in seen:
            return 0                     # a cycle is refused earlier
        st = pkgs[h]
        need = [providers[i.id] for i in st.critical()
                if i.id in providers and providers[i.id] != h and not i.flags & I_FALLBACK]
        val = 0 if not need else 1 + max(d(p, seen + (h,)) for p in need)
        depth[h] = val
        return val

    rank = {r: n for n, r in enumerate(BOOT_ORDER)}
    # depth 0 is "nothing it needs" — the driver, and also the packages that
    # need nothing *and* are not part of the boot (a tool, an extension). Two
    # levels inside one depth: the boot first, then everything that can wait.
    boot = {h: (1 if ROLE_LIFETIME[pkgs[h].role] not in ("one-shot", "opportunistic",
                                                       "scheduled", "load-on-bind")
                else 2) for h in pkgs}
    return sorted(pkgs, key=lambda h: (d(h), boot[h], rank.get(pkgs[h].role, 99), h))


def admit(pkgs):
    """`(order, refusals)` — the boot plan, and every package that cannot join it.

    Four refusals, each naming a different repair, which is the same test §2.7
    applies to an error code:

      * `NotFound` — a critical interface has no provider. Repair: install it.
      * `IncompatibleAbi` — a provider exists at another major. Repair: rebuild
        one of the two against the other's interface version.
      * `BadSession` — a dependency cycle among critical interfaces. Repair: break
        the cycle; no ordering exists.
      * `Denied` — a resident role whose only provider is a non-resident one, so
        the dependency would die with its provider. Repair: promote or inline it.
    """
    providers = declared_publishers(pkgs)
    # two passes: a *version* disagreement is reported before a *missing* one, so a
    # boot log names the absence of a provider only when there really is none
    have = set()
    for st in pkgs.values():
        have.update(i.id for i in st.publishes())

    refusals, live = [], {}
    for h, st in pkgs.items():
        bad = False
        for i in st.critical():
            if i.flags & I_FALLBACK:
                continue
            if i.id not in have:
                refusals.append(Refusal(h, "NotFound",
                                        f"interface 0x{i.id:04X} has no provider"))
                bad = True
                continue
            p = providers[i.id]
            mine = next((x for x in st.consumes() if x.id == i.id), None)
            theirs = next((x for x in pkgs[p].publishes() if x.id == i.id), None)
            if mine and theirs and mine.major != theirs.major:
                refusals.append(Refusal(
                    h, "IncompatibleAbi",
                    f"needs 0x{i.id:04X} v{mine.major}.{mine.minor}, "
                    f"{p} provides v{theirs.major}.{theirs.minor}"))
                bad = True
        if not bad:
            live[h] = st

    # cycles among critical edges, found on the survivors
    prov = declared_publishers(live)
    colour = {}

    def visit(h, path):
        colour[h] = 1
        st = live[h]
        for i in st.critical():
            p = prov.get(i.id)
            if p is None or p == h or i.flags & I_FALLBACK:
                continue
            if colour.get(p) == 1:
                return path[path.index(p):] + [p] if p in path else path + [p]
            if colour.get(p) is None:
                got = visit(p, path + [p])
                if got:
                    return got
        colour[h] = 2
        return None

    for h in list(live):
        if colour.get(h) is None:
            cyc = visit(h, [h])
            if cyc:
                refusals.append(Refusal(cyc[0], "BadSession",
                                        "critical dependency cycle: " +
                                        " -> ".join(map(str, cyc))))
                for c in set(cyc):
                    live.pop(c, None)

    # a resident package may not depend on an on-demand one
    for h, st in list(live.items()):
        if ROLE_LIFETIME[st.role] != "resident":
            continue
        for i in st.critical():
            p = prov.get(i.id)
            if p and p != h and ROLE_LIFETIME[live[p].role] in ("on-demand", "one-shot", "scheduled"):
                refusals.append(Refusal(
                    h, "Denied",
                    f"resident {ROLE_NAME[st.role]} depends on {p} "
                    f"({ROLE_LIFETIME[live[p].role]}), which may stop while it runs"))
                live.pop(h, None)
                break

    return order(live), refusals


# --------------------------------------------------------------------------
# the numbers that decide whether the roles are worth a byte
# --------------------------------------------------------------------------

def boot_cost(pkgs, order_=None):
    """Two numbers a loader cares about: sequential start ms, and parallel ms.

    `budget_ms` is the time a role may take to reach "ready". A loader that starts
    independent packages concurrently is bounded by the deepest *dependency chain*,
    not by the sum, which is the entire argument for declaring interfaces: without
    the declarations every package looks independent and a loader can only run
    them one at a time and hope.
    """
    order_ = order_ or order(pkgs)
    providers = declared_publishers(pkgs)
    depth = {}

    def depth_of(h, seen=()):
        if h in depth:
            return depth[h]
        if h in seen:
            return 0
        need = [providers[i.id] for i in pkgs[h].critical()
                if i.id in providers and providers[i.id] != h
                and not i.flags & I_FALLBACK]
        depth[h] = 0 if not need else 1 + max(depth_of(p, seen + (h,)) for p in need)
        return depth[h]

    for h in order_:
        depth_of(h)
    seq = sum(pkgs[h].budget_ms for h in order_)
    chains = defaultdict(int)
    for h in order_:
        chains[depth[h]] += pkgs[h].budget_ms
    # parallel = the deepest chain's sum, which is what a dependency-aware
    # scheduler can achieve; a chain of one level starts in one round
    par = 0
    for level in sorted(chains):
        par = max(par, sum(pkgs[h].budget_ms for h in order_ if depth[h] == level))
    block = sum(pkgs[h].budget_ms for h in order_ if pkgs[h].flags & pkgs[h].S_MAY_BLOCK_BOOT)
    return dict(packages=len(order_), sequential_ms=seq, parallel_ms=par,
                boot_chain=block, max_depth=max(depth.values(), default=0),
                resident=sum(1 for h in order_ if ROLE_LIFETIME[pkgs[h].role] == "resident"))


def catalogue():
    """Every role with the contract a loader enforces, and why it is not an app."""
    return [dict(role=ROLE_NAME[i], lifetime=ROLE_LIFETIME[i],
                 deadline_ms=ROLE_DEADLINE_MS[i], restart=ROLE_RESTART[i],
                 blocks_boot=ROLE_BLOCKS_BOOT[i], summary=ROLE_SUMMARY[i])
            for i in range(len(ROLES))]
