import maplibregl from 'maplibre-gl'
import 'maplibre-gl/dist/maplibre-gl.css'
import workerUrl from 'maplibre-gl/dist/maplibre-gl-csp-worker.js?url'
import { useEffect, useRef, useState } from 'react'
import { loadMapAt, type MapData } from '../cabin/maps/mapData'
import { installSeaProtocol } from '../cabin/maps/seaProtocol'
import { toLngLat } from '../cabin/maps/projection'
import { mapStyle } from '../cabin/maps/style'
import { type LabelBox, placeLabel } from './labels'

/**
 * The navigation map the cluster shows in its middle when the setting's on (`ui/src/cluster/main.tsx`, fed by
 * `ui/src/cabin/cluster/ClusterFeed.tsx`): the cabin's own map style over its map data (`https://westplay.maps`),
 * the route as a line, and the truck's arrow at a fixed place on it, the map turning under it.
 *
 * The cluster's page is no cabin page: it has no host messages, so the map's folder and the route come through
 * `localStorage` with it. With no map data read (none built, or the folder not served yet), the route is still
 * drawn on the map's ground: the page keeps the shape of the drive, not a blank.
 */

// MapLibre's worker as its own file (inlined, it never starts once Vite has pre-bundled it).
maplibregl.setWorkerUrl(workerUrl)
// The cluster runs in a separate WebView. Its MapLibre has its own protocol registry.
installSeaProtocol()

/** Where the truck's arrow sits on the map (share of its height from the top), leaving the road ahead in view. */
const PUCK_FROM_TOP = 0.64
const ZOOM = 15.2
const PITCH = 46
/** The most city names drawn at once. */
const LABELS = 10

/** The map's `places` file, as far as its names go. */
interface PlaceFile {
  kind: string
  name?: string
  localized?: string
  at: [number, number]
}

/**
 * The map's bearing for the truck's heading: the game turns its heading the other way round (its 0 is north
 * and it grows anticlockwise), while MapLibre's bearing grows clockwise, so the road ahead stood behind the
 * arrow until it was negated.
 */
function bearingOf(heading: number): number {
  return -heading * 360
}

/** What the map shows with no map data behind it: the page's own ground, so the route still reads. */
function groundOnly(): maplibregl.StyleSpecification {
  return {
    version: 8,
    sources: {},
    layers: [{ id: 'cluster-ground', type: 'background', paint: { 'background-color': '#0b1526' } }],
  }
}

/** The cabin's style (or bare ground), with the route's own source and line in it when there's a route to draw: the
 *  line is on from the first frame, and the map itself shows with or without one. */
function routeStyle(data: MapData | null, line: number[][]): maplibregl.StyleSpecification {
  const style = data ? mapStyle('dark', data) : groundOnly()
  return line.length > 1 ? withRoute(style, line) : style
}

/** `style` with the route's source and line added. */
function withRoute(style: maplibregl.StyleSpecification, line: number[][]): maplibregl.StyleSpecification {
  return {
    ...style,
    sources: {
      ...style.sources,
      [ROUTE_SOURCE]: { type: 'geojson', lineMetrics: false, data: lineOf(line) },
    },
    layers: [
      ...style.layers,
      {
        id: ROUTE_LAYER,
        type: 'line',
        source: ROUTE_SOURCE,
        layout: { 'line-cap': 'round', 'line-join': 'round' },
        paint: { 'line-color': '#5ac8ff', 'line-width': 7, 'line-opacity': 0.95 },
      },
    ],
  }
}

const ROUTE_SOURCE = 'cluster-route'
const ROUTE_LAYER = 'cluster-route-line'

/** The route from the truck's own point on it onward: the part driven is dropped, as the cabin's own map draws
 *  it (maps/route.ts: the line starts where the truck is on the road). The nearest vertex is where the truck is —
 *  the route is written thinned, a vertex every few tens of metres, so that is within a stretch of it.
 *
 *  `around` is the vertex the last look found (its own index on the route, -1 for none): the search stays on the
 *  stretch about it. A route that doubles back on itself — the return leg beside the way in, a pass's hairpins —
 *  has the *other* leg's vertex just as near once the truck is on the shared stretch, and a search of the whole
 *  route jumped there every frame: the line then began on the other leg and the stretch between vanished and came
 *  back (owner 2026-12-04: 「返程路线一闪一闪」). */
function aheadFrom(line: number[][], pos: [number, number], around = -1): number {
  if (line.length < 2) return 0
  const nearest = (first: number, last: number) => {
    let at = first
    let best = Number.POSITIVE_INFINITY
    for (let index = first; index <= last; index++) {
      const away = (line[index][0] - pos[0]) ** 2 + (line[index][1] - pos[1]) ** 2
      if (away < best) {
        best = away
        at = index
      }
    }
    return { at, best }
  }
  if (around < 0) return nearest(0, line.length - 1).at
  // The stretch about the last vertex: a little behind it (the truck drifts about on a spot) and far enough ahead
  // for the quickest frame (a vertex every few tens of metres).
  const found = nearest(Math.max(0, around - 40), Math.min(line.length - 1, around + 400))
  // Nothing near on that stretch (another route taken, the truck put far down the road): the whole route again.
  return found.best > 200 * 200 ? nearest(0, line.length - 1).at : found.at
}

export interface NavMapProps {
  /** The map's folder (`https://westplay.maps/<folder>`) and its build. */
  base: string
  built: number | null
  /** The route, in the game's ground plane (metres: x east, z south), a flat list of points. */
  line: number[][]
  /** The truck's own place on that plane, and its heading in turns (0 = north). */
  pos: [number, number]
  heading: number
}

export function NavMap({ base, built, line, pos, heading }: NavMapProps) {
  const box = useRef<HTMLDivElement | null>(null)
  const labels = useRef<HTMLDivElement | null>(null)
  // The places' names (the map's `places` file): the cities, by their own name, once read.
  const cities = useRef<{ lng: number; lat: number; name: string; width: number; height: number }[]>([])
  const drawn = useRef<HTMLSpanElement[]>([])
  const map = useRef<maplibregl.Map | null>(null)
  const [problem, setProblem] = useState('')
  const latest = useRef({ line, pos, heading })
  latest.current = { line, pos, heading }
  // Where on the route the line was cut (the truck's nearest vertex): the source is redrawn only as that moves,
  // not on every frame the truck does (a long route's points are many).
  const cut = useRef(-1)
  // The route the cut belongs to (its length and ends): the feed writes the same route afresh every time, and the
  // page mustn't start it over for those (see the effect below).
  const routeKey = useRef('')

  // The map itself: made once per map folder.
  useEffect(() => {
    let disposed = false
    const container = box.current
    if (!container) return
    const start = async () => {
      try {
        const data: MapData | null = await loadMapAt(base, built).catch(() => null)
        if (disposed) return
        const map_ = new maplibregl.Map({
          container,
          // No map data read: the cabin's style would ask for tiles that aren't there, so the page keeps a bare
          // ground of its own and the route still shows over it.
          style: routeStyle(data, latest.current.line.slice(aheadFrom(latest.current.line, latest.current.pos))),
          center: toLngLat(latest.current.pos[0], latest.current.pos[1]),
          zoom: ZOOM,
          pitch: PITCH,
          bearing: bearingOf(latest.current.heading),
          interactive: false,
          attributionControl: false,
          fadeDuration: 0,
        })
        map.current = map_
        map_.on('load', follow)
        map_.on('error', (event) => setProblem(String(event.error ?? 'error')))
        // The names, once the map's own file is read: the cities only, the biggest towns being what a driver
        // looks for on a map this small.
        if (data?.places) {
          void fetch(data.places)
            .then((response) => (response.ok ? (response.json() as Promise<PlaceFile[]>) : null))
            .then((file) => {
              if (disposed || !file || !labels.current) return
              // Cache the real advances, including CJK fallback fonts, once per map file.
              const style = getComputedStyle(labels.current)
              const context = document.createElement('canvas').getContext('2d')
              if (context) context.font = `${style.fontWeight} ${style.fontSize} ${style.fontFamily}`
              const height = Math.ceil(parseFloat(style.lineHeight))
              cities.current = file
                .filter((place) => place.kind === 'city' && place.at)
                .map((place) => {
                  const name = place.localized ?? place.name ?? ''
                  const width = Math.ceil(context?.measureText(name).width ?? name.length * height)
                  return { lng: place.at[0], lat: place.at[1], name, width, height }
                })
                .filter((place) => place.name)
              placeNames()
            })
            .catch(() => undefined)
        }
      } catch (error) {
        setProblem(String(error))
      }
    }
    void start()
    return () => {
      disposed = true
      map.current?.remove()
      map.current = null
    }
  }, [base, built])

  // The route as it changes (a plan made in the cabin, another route, none yet): drawn once there's one, cleared
  // when it's gone, the map and the arrow staying either way. Only the part ahead of the truck is drawn.
  // The feed writes the route afresh every time (a new array of the same points): the page starts the cut over
  // only for a route it hadn't seen, by its ends and length, or every write redrew it from a search of the whole.
  useEffect(() => {
    const first = line[0]
    const end = line[line.length - 1]
    const key = `${line.length}|${first?.[0]},${first?.[1]}|${end?.[0]},${end?.[1]}`
    if (key !== routeKey.current) {
      routeKey.current = key
      cut.current = -1
    }
    drawAhead()
  }, [line])

  // The truck's place on the map, every frame the cabin writes: the map turns under the arrow.
  useEffect(() => {
    follow()
  }, [pos, heading])

  /** The route ahead of the truck, as the map's source: made once there's one, then its start moved on as the truck
   *  goes (a route driven all the way through leaves nothing to draw, but the map's ground and the arrow). */
  function drawAhead() {
    const map_ = map.current
    if (!map_ || !map_.isStyleLoaded()) return
    const { line, pos } = latest.current
    const from = aheadFrom(line, pos, cut.current)
    if (from === cut.current) return
    cut.current = from
    const ahead = line.slice(from)
    const source = map_.getSource(ROUTE_SOURCE) as maplibregl.GeoJSONSource | undefined
    if (!source) {
      if (ahead.length < 2) return
      map_.addSource(ROUTE_SOURCE, { type: 'geojson', lineMetrics: false, data: lineOf(ahead) })
      map_.addLayer({
        id: ROUTE_LAYER,
        type: 'line',
        source: ROUTE_SOURCE,
        layout: { 'line-cap': 'round', 'line-join': 'round' },
        paint: { 'line-color': '#5ac8ff', 'line-width': 7, 'line-opacity': 0.95 },
      })
      return
    }
    source.setData(lineOf(ahead))
  }

  function follow() {
    const map_ = map.current
    if (!map_) return
    const { pos, heading } = latest.current
    const bearing = bearingOf(heading)
    const box_ = map_.getContainer()
    const width = box_.clientWidth
    const height = box_.clientHeight
    // The arrow sits below the middle (the road ahead in view), so the centre the camera holds is not the truck
    // but a point that far past it: aimed by projecting the truck and moving the centre the distance it missed,
    // twice (the pitch makes the ground's pixels uneven above and below the middle).
    const target = height * PUCK_FROM_TOP
    const truck = toLngLat(pos[0], pos[1])
    map_.jumpTo({ center: truck, bearing })
    for (let pass = 0; pass < 2; pass++) {
      const at = map_.project(truck)
      const missed = target - at.y
      if (Math.abs(missed) < 1.5) break
      map_.jumpTo({ center: map_.unproject([width / 2, height / 2 - missed]), bearing })
    }
    // The line drawn from the truck on: the part it has driven is off it.
    drawAhead()
    placeNames()
  }

  /** The cities' names where they fall on the map, the nearest kept and none overlapping. */
  function placeNames() {
    const map_ = map.current
    const holder = labels.current
    if (!map_ || !holder || !cities.current.length) return
    const truck = toLngLat(latest.current.pos[0], latest.current.pos[1])
    // The nearest few by ground distance first (nothing sorts a whole country every frame).
    const near: { city: (typeof cities.current)[number]; away: number }[] = []
    for (const city of cities.current) {
      const away = (city.lng - truck[0]) ** 2 + (city.lat - truck[1]) ** 2
      if (near.length < 40 || away < near[near.length - 1].away) {
        near.push({ city, away })
        near.sort((a, b) => a.away - b.away)
        if (near.length > 40) near.pop()
      }
    }
    const width = holder.clientWidth
    const height = holder.clientHeight
    const arrow = { x: width / 2, y: height * PUCK_FROM_TOP, width: 26, height: 26 }
    const shown: (LabelBox & { name: string })[] = []
    for (const { city } of near) {
      const point = map_.project([city.lng, city.lat])
      if (point.x < 10 || point.y < 10 || point.x > width - 10 || point.y > height - 10) continue
      const label = placeLabel(
        { x: point.x, y: point.y, width: city.width, height: city.height },
        { width, height },
        arrow,
        shown,
      )
      if (!label) continue
      shown.push({ ...label, name: city.name })
      if (shown.length >= LABELS) break
    }
    // Drawn by hand (the page re-renders every frame otherwise): the same spans, moved.
    while (drawn.current.length < shown.length) {
      const span = document.createElement('span')
      span.className = 'nav-label'
      holder.appendChild(span)
      drawn.current.push(span)
    }
    drawn.current.forEach((span, index) => {
      const label = shown[index]
      if (!label) {
        span.style.display = 'none'
        return
      }
      span.style.display = ''
      span.textContent = label.name
      span.style.transform = `translate(-50%, -50%) translate(${label.x.toFixed(1)}px, ${label.y.toFixed(1)}px)`
    })
  }

  return (
    <div className="nav" data-problem={problem || undefined}>
      <div className="nav-map" ref={box} />
      <div className="nav-labels" ref={labels} aria-hidden />
      {/* The truck: the camera keeps it here, the map turning under it. */}
      <div className="nav-puck" style={{ top: `${PUCK_FROM_TOP * 100}%` }} aria-hidden>
        <svg viewBox="0 0 32 32">
          <path d="M16 3.5 25 26l-9-5.6L7 26z" fill="#eaf4ff" stroke="rgba(10,24,40,0.75)" strokeWidth="1.4" />
        </svg>
      </div>
    </div>
  )
}

/** The route's points as a map line (points fewer than a line: an empty one, nothing drawn). */
function lineOf(points: number[][]): Parameters<maplibregl.GeoJSONSource['setData']>[0] {
  if (points.length < 2) {
    return { type: 'Feature', properties: {}, geometry: { type: 'MultiLineString', coordinates: [] } }
  }
  return {
    type: 'Feature',
    properties: {},
    geometry: {
      type: 'LineString',
      coordinates: points.map(([x, z]) => toLngLat(x, z)),
    },
  }
}
