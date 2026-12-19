import { useEffect, useLayoutEffect, useRef } from 'react'
import { guidanceOf, type Maneuver } from '../maps/guidance'
import { currentMapBase } from '../maps/mapData'
import { routeSpans } from '../maps/route'
import { useLive } from '../state/store'
import { useNowPlayingTrack } from '../dashboard/useNowPlaying'

/**
 * Tells the instrument cluster's page what to draw (`ui/src/cluster/main.tsx`): the game's telemetry, the truck's
 * tanks, and the song Now Playing shows, in the same origin's `localStorage` (`westplay-cluster`). The cluster's
 * page, in the host's other WebView on the cabin's profile, reads it as it changes (`storage` events on it).
 *
 * Written every frame while anything differs, and every second and a half all the same (the page drops
 * what's older than five seconds: the app closed, and the cluster draws nothing, the game's own showing through).
 */

const KEY = 'westplay-cluster'
/** The route the cluster's navigation map draws, kept apart: it's long and changes rarely (a new route, another
 * map), while the truck's pose changes every frame. Written by the same feed. */
const NAV_KEY = 'westplay-nav'
/** The most points of a route the cluster's map is given (a long one is thinned to this). */
const NAV_POINTS = 2400
// Written every frame the head unit draws (below), the same payload skipped: the cluster's numbers
// then move at the cabin page's own refresh, not on a clock of their own.
const HEARTBEAT_MS = 1500
/** How many kilometres the trip's own fuel remembers before it forgets half of it: a long drive's start stops
 * weighing as much as the last hours (below). */
const TRIP_MEMORY_KM = 300

/**
 * The trip's own fuel: litres burnt and kilometres driven since the tank was last filled, and since the truck
 * changed (`resetTrip`). The cluster's hundred kilometres' litres comes from it (below).
 */
const trip = { fuel: null as number | null, odo: null as number | null, litres: 0, km: 0, at: 0 }
/** The truck the trip's own fuel was started in (its id): another one resets it. */
let tripTruck = ''

/** A truck changed or a new session: the trip's own average starts from nothing. */
function resetTrip() {
  trip.fuel = null
  trip.odo = null
  trip.litres = 0
  trip.km = 0
  trip.at = 0
}

/**
 * The trip's hundred kilometres' litres, off what the tank actually gave: the litres it lost over the kilometres
 * the truck went, not the tank's own guess (litres left over kilometres left), which sits at the same figure all
 * trip — 23.0 L/100km, however it drove (owner 2026-12-11). The game gives no average of its own (`Telemetry`).
 * The odometer is the kilometres when the host sends it; the speed's share of the frames stands in for it when
 * it doesn't. `0` until the trip has a kilometre to divide by (the caller falls back to the tank's own figure).
 */
function tripPer100(fuel: number, odo: number, speed: number, now: number): number {
  const since = trip.at ? Math.min(Math.max(now - trip.at, 0), 2000) : 0
  trip.at = now
  if (!(fuel > 0)) return 0
  if (trip.fuel !== null) {
    const odometer =
      odo > 0 && trip.odo !== null && odo >= trip.odo && odo - trip.odo < 20
        ? odo - trip.odo
        : (Math.abs(speed) * since) / 1000
    trip.km += Math.max(0, odometer)
    if (fuel > trip.fuel + 3) {
      // Filled up (three litres clear of the gauge's own rounding): the trip's average starts again, the litres
      // before it the last tank's.
      trip.litres = 0
      trip.km = 0
    } else if (fuel < trip.fuel) {
      trip.litres += trip.fuel - fuel
    }
  }
  trip.fuel = fuel
  if (odo > 0) trip.odo = odo
  if (trip.km > TRIP_MEMORY_KM) {
    trip.litres /= 2
    trip.km /= 2
  }
  return trip.km >= 1 ? (trip.litres / trip.km) * 100 : 0
}

/** What the dashboard shows it's in: "12", "R", "N". The game says it twice: the gearbox's number (`engine.gear`,
 * which counts the box's own gears) and the one its dashboard shows (`displayed.gear`) — the latter is the dashboards'
 * on every truck but the Scania S and R, whose 12 + 2 range box runs a gear ahead of both (the owner checked it
 * 2026-11-28, and again 2026-12-01: our "6" against the truck's own "5"), so theirs are shown one down whichever of
 * the two the game gave us. First stays first (a stop's "1" is likelier right than "N"). */
function gearOf(gear: number, displayed: number, truck: string): string {
  const showed = displayed !== 0
  const raw = showed ? displayed : gear
  if (raw < 0) return 'R'
  if (raw === 0) return 'N'
  if (raw === 1) return '1'
  const ahead = /scania\.(s|r)_/i.test(truck)
  return String(ahead ? raw - 1 : raw)
}

/** The turn ahead as the cluster is told it: the cabin's card's own step (the game's junctions and its distance
 * left, the same figures its GPS says), small enough to write on every frame. `null` without one. */
function guideOf(
  route: { distances: number[]; maneuvers: Maneuver[] } | null,
  next: number,
  distanceLeft: number,
) {
  if (!route) return null
  const guidance = guidanceOf(route.distances, route.maneuvers, next, distanceLeft)
  if (!guidance) return null
  const step = guidance.step
  const turn = step.kind === 'turn' ? step.maneuver : null
  return {
    turn: turn ? turn.turn : 'arrive',
    angle: turn ? turn.angle : 0,
    exit: turn ? turn.exit : null,
    distance: guidance.distance,
  }
}

export function ClusterFeed() {
  const telemetry = useLive((state) => state.telemetry)
  const truck = useLive((state) => state.truck)
  const route = useLive((state) => state.route)
  const routeNext = useLive((state) => state.routeNext)
  const track = useNowPlayingTrack()
  const latest = useRef({ telemetry, truck, track, route, routeNext })
  useLayoutEffect(() => {
    latest.current = { telemetry, truck, track, route, routeNext }
  }, [telemetry, truck, track, route, routeNext])

  useEffect(() => {
    let written = ''
    let at = 0
    // The navigation map's own data: written only when it changes (a new route, another map).
    let writtenNav = ''
    let navAt = 0
    const writeNav = (now: number) => {
      const { route } = latest.current
      const map = currentMapBase()
      if (!map) return
      const spans = route ? routeSpans(route.nodes, route.paths, route.shifts) : []
      // One line of all the route's points, thinned to what the cluster's map draws.
      const points = spans.flat()
      const step = Math.max(1, Math.ceil(points.length / NAV_POINTS))
      const line: number[][] = []
      for (let i = 0; i < points.length; i += step) line.push([points[i][0], points[i][1]])
      const end = points.length ? [points[points.length - 1][0], points[points.length - 1][1]] : null
      if (end && (line.length === 0 || line[line.length - 1][0] !== end[0] || line[line.length - 1][1] !== end[1])) {
        line.push(end)
      }
      const nav = { base: map.base, built: map.built, line }
      const payload = JSON.stringify(nav)
      // The route's points unchanged: rewritten every few seconds only, for a page that reloaded.
      if (payload === writtenNav && now - navAt < 5000) return
      writtenNav = payload
      navAt = now
      try {
        localStorage.setItem(NAV_KEY, JSON.stringify({ ...nav, at: now }))
      } catch {
        // Storage full or refused: the cluster's map keeps the route it had.
      }
    }
    const write = () => {
      const { telemetry, truck, track, route, routeNext } = latest.current
      // No game (its telemetry stops coming): nothing written, and the page drops what it had after a few
      // seconds — the game's own cluster shows as it is.
      if (!telemetry) return
      const now = Date.now()
      // Another truck (or a session that started again): its own trip's fuel is not the last one's.
      const truckId = truck?.id ?? ''
      if (truckId !== tripTruck) {
        tripTruck = truckId
        resetTrip()
      }
      const odo = telemetry.odometer ?? 0
      // Litres a hundred kilometres off what the tank gave over the kilometres driven (`tripPer100`), and the
      // tank's own figure (litres left over kilometres left) until the trip has a kilometre of its own.
      const per100 =
        tripPer100(telemetry.fuel, odo, telemetry.speed, now) ||
        (telemetry.fuelRange > 1 && telemetry.fuel > 0 ? (telemetry.fuel / telemetry.fuelRange) * 100 : 0)
      const data = {
        speed: Math.abs(telemetry.speed) * 3.6,
        rpm: telemetry.engineRpm,
        gear: gearOf(telemetry.gear, telemetry.displayedGear ?? 0, truck?.id ?? ''),
        fuel: truck?.fuelCapacity ? Math.min(Math.max(telemetry.fuel / truck.fuelCapacity, 0), 1) : 0,
        range: telemetry.fuelRange,
        per100,
        odo: telemetry.odometer ?? 0,
        limit: telemetry.navigationSpeedLimit * 3.6,
        air: telemetry.brakeAirPressure ?? 0,
        adblue: telemetry.adblue ?? 0,
        cruise: telemetry.cruiseControlSpeed * 3.6,
        title: track?.title ?? '',
        by: track?.by ?? '',
        artwork: track?.artwork ?? null,
        playing: track?.playing ?? false,
        // The lamps top middle: the side markers, the beams and the indicators.
        lights: {
          parking: telemetry.parkingLights ?? false,
          low: telemetry.lowBeam,
          high: telemetry.highBeam,
          left: telemetry.leftBlinker,
          right: telemetry.rightBlinker,
        },
        // The parking brake set, drawn as its own red lamp beside the others (owner 2026-12-01).
        parkingBrake: telemetry.parkingBrake ?? false,
        // The navigation map is always on (owner 2026-11-28: its switch went, the map's place is the cluster's
        // middle), with where the truck is on it: the game's ground plane, x east and z south, and the heading in
        // turns (0 = north).
        nav: true,
        // The cluster's own key's (I) presses so far (the plugin's count): the cluster's page flips its middle on
        // one it hadn't seen, and keeps it (`ui/src/cluster/main.tsx`).
        toggles: useLive.getState().clusterToggles,
        pos: [telemetry.x, telemetry.z],
        heading: telemetry.heading,
        // The turn ahead, the cabin's own card's (`guidanceOf`: the game's own junctions and distance left): the
        // cluster keeps guiding while its middle shows the song instead of the map (owner 2026-11-29).
        guide: guideOf(route, routeNext, telemetry.navigationDistance ?? 0),
      }
      const payload = JSON.stringify(data)
      // The pose is told first: the map's line may be older than the truck.
      writeNav(now)
      if (payload === written && now - at < HEARTBEAT_MS) return
      written = payload
      at = now
      try {
        localStorage.setItem(KEY, JSON.stringify({ ...data, at: now }))
      } catch {
        // Storage full or refused: the cluster keeps the last it had.
      }
    }
    write()
    // One write per drawn frame, so the cluster keeps the head unit's rate; a slow clock stays as the
    // fallback for a page whose frames have stopped (the cluster would blank after five seconds there).
    let raf = requestAnimationFrame(function loop() {
      write()
      raf = requestAnimationFrame(loop)
    })
    const slow = setInterval(write, 1000)
    return () => {
      cancelAnimationFrame(raf)
      clearInterval(slow)
    }
  }, [])

  return null
}
