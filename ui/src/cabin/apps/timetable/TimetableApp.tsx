import { useState } from 'react'
import { formatGameTime, formatTripDistance, formatTripTime } from '../../../shared/format'
import { formatDeadline } from '../../dashboard/destination'
import { useLive } from '../../state/store'
import { useText } from '../../state/text'
import './timetable.css'

// The pace the game's own arrival is driven at: measured in the cab 2026-12-06 by pausing and reading both sides at
// the same game minute (276415, 19 km left) — the task page said +2 h 37 min (27 minutes' driving), the navigation
// time said 19, so the game takes the road at 0.7 of the navigation's speed (42.2 against 60 km/h). Standing at the
// leg's origin the two agree without it, the game using the leg's planned time there (the branch below).
const GAME_PACE = 0.7

/**
 * The passenger timetable: where the coach is on a passenger job, how far the leg has left, when it's due and
 * whether the drive is on time, late or early. The SDK's `bus_job` has only the legs' count and the one being
 * driven, so the itinerary itself (its stops, each leg's planned time) comes from the player's save
 * (state/store.ts `schedule`, read by the host from `player_bus_job_stage`). Everything that changes as the
 * coach drives is live, though: the leg is the SDK's current one, and the distance left is the SDK's
 * `navigation.distance` — on a passenger job the game routes to the next stop, so that is the leg's left over,
 * counting down as the coach moves. The save's `planned_distance` less its count of driven metres is the
 * fallback (a route that reads past the leg's own). The time left is that distance at the speed the coach is
 * making (its cruise when stopped; the leg's planned time covers ferries and stops, so it can't be scaled by
 * distance), and the save's due time is what the drive is measured against, so being on time shows the whole
 * way. With no passenger job it says there is no timetable (owner 2026-12-04; live figures owner 2026-12-06).
 */
export function TimetableApp() {
  const text = useText()
  const words = text.timetable
  const telemetry = useLive((state) => state.telemetry)
  const job = useLive((state) => state.job)
  const coach = useLive((state) => state.coach)
  const schedule = useLive((state) => state.schedule)
  const route = useLive((state) => state.route)
  const routeNext = useLive((state) => state.routeNext)
  const mph = useLive((state) => state.mph)
  // The leg's start: the navigation distance where the leg began, so the kilometres it has counted down since are
  // the leg's own. A page opened mid-leg starts the count at nothing and the save's driven metres carry it.
  const [progress, setProgress] = useState<{ key: number; km: number | null; last: number; ferry: number } | null>(null)

  if (!coach || !telemetry) {
    if (progress) setProgress(null)
    return (
      <section className="app-panel tt-app tt-empty" aria-label={text.apps.timetable}>
        <ClockMark />
        <h2 className="tt-empty-title">{words.noJob}</h2>
        <p className="tt-empty-note">{words.noJobDetail}</p>
      </section>
    )
  }

  // The leg the coach is on, by the SDK's index (it moves on the moment the coach pulls in); the save's own when
  // its list doesn't reach that far.
  const leg = schedule
    ? (schedule.stages[coach.currentStage] ??
      schedule.stages[schedule.stage] ??
      schedule.stages[schedule.stages.length - 1])
    : undefined
  // The leg's own numbers when the game's routing agrees with it; the route's, otherwise. The route's node
  // distances count from the node the coach is on to the next stop it routes to, read live each sample, so the
  // leg's left over counts down as the coach drives; the SDK's `navigation.distance` (to the same next target)
  // is the fallback, and the save's own count the last.
  const stopAt = route?.coachStops?.find((index) => index >= routeNext) ?? route?.activeEnd ?? null
  const here = route?.distances[routeNext]
  const there = stopAt !== null ? route?.distances[stopAt] : undefined
  const routeKm = here !== undefined && there !== undefined ? Math.max(0, here - there) / 1000 : null
  const navKm = telemetry.navigationDistance > 0 ? telemetry.navigationDistance / 1000 : null
  const liveKm =
    routeKm !== null && leg && routeKm <= leg.distance + 0.5
      ? routeKm
      : navKm !== null && leg && navKm <= leg.distance + 0.5
        ? navKm
        : null
  const leftKm = leg ? (liveKm ?? Math.max(0, leg.distance - leg.travelled / 1000)) : telemetry.navigationDistance / 1000
  // The time left is the game's own formula, measured in the cab against the task page (owner, 2026-12-06): the
  // `+1 h 23 min` there is the arrival the game simulates less the one planned, and it simulates that arrival as
  // the clock now plus the leg's planned time counted over the part of the leg still ahead — all of it where the
  // coach hasn't moved, so every minute spent standing adds a minute of delay, and the crossing (time passes, no
  // distance) keeps it late; driving takes minutes back. The part ahead is the leg's kilometres less those the
  // navigation distance has counted down since the leg began. The SDK's `job.remaining.time` comes first when the
  // game sends one, and the save's own count last.
  const cruising = telemetry.speed > 10 ? telemetry.speed : 70
  const gameLeft = job?.remainingTime ?? 0
  const legShare = route?.legRatio
  const legKey = coach.currentStage
  const segKm = leg ? leg.distance : 0
  const now = telemetry.gameTime
  // A ferry moves the coach and the clock in one go (Bastia: 06:36 to 20:38, 461 km of sea): the hours it took
  // come out of the leg's planned time, since only the road ahead is left to drive.
  const current = progress?.key === legKey && now >= progress.last ? progress : null
  const clockJump = now - (current?.last ?? now)
  const ferryJump = (current?.ferry ?? 0) + (clockJump > 30 ? clockJump : 0)
  const startKm = current?.km ?? (leg && navKm !== null ? navKm + leg.travelled / 1000 : null)
  if (!current || current.last !== now || current.km !== startKm) {
    setProgress({ key: legKey, km: startKm, last: now, ferry: ferryJump })
  }
  const drivenKm = leg ? Math.max(leg.travelled / 1000, navKm !== null && startKm !== null ? startKm - navKm : 0) : 0
  // The kilometres to the next stop the route's own nodes give, where they're the leg's (past a ferry the navigation
  // distance has counted the sea as driven, which no share of the leg's kilometres can hold); otherwise the leg's
  // own less what the navigation has counted down.
  const routeLeftKm = routeKm !== null && routeKm >= 0 && routeKm <= segKm + 5 ? routeKm : null
  // The navigation distance counts down to the same next stop, so it is the leg's own remainder where the route's
  // nodes give none (owner, 2026-12-07 16:02, stage 6/9 Verona→Zürich: 3 km left of 472 read as 472, the leg's
  // `travelled` had not caught up, and the timetable said `晚点 5 小时 46 分钟` where the task page said `-1 时 0 分`).
  const navLeftKm = navKm !== null && navKm >= 0 && navKm <= segKm + 5 ? navKm : null
  const remainKm = routeLeftKm ?? navLeftKm ?? Math.max(0, segKm - Math.min(drivenKm, segKm))
  const leftShare = segKm > 1 ? Math.max(0, Math.min(1, remainKm / segKm)) : 1
  // Under way (or past the crossing), the road ahead is all that's left: the game's own time to the end of the run,
  // taken for the leg's share of its kilometres. Standing at the origin the leg's planned time stands, so every
  // minute of waiting is a minute late, as the game has it.
  // Under way the road ahead is all that's left, and the game's own forecast from there is its time to the next
  // stop (`navigation.time`, seconds), not the stage's whole planned minutes: 3 km and 7 minutes left of a 472 km
  // stage read `-1 时 0 分` on the task page while the stage's own minutes made this say `晚点 5 小时 46 分钟`
  // (owner, 2026-12-07 16:02). Standing at the origin there is no navigation time worth using, so the stage's
  // planned minutes stand and every minute of waiting is a minute late.
  const underWay = navLeftKm !== null && segKm > 1 && navLeftKm < segKm * 0.995
  const left =
    gameLeft > 0
      ? gameLeft
      : underWay && telemetry.navigationTime > 0
        ? telemetry.navigationTime / 60 / GAME_PACE
        : leg && leg.stageTime > 0
          ? Math.max(0, leg.stageTime - ferryJump) * leftShare
          : legShare != null && legShare > 0 && telemetry.navigationTime > 0
            ? (telemetry.navigationTime / 60) * Math.min(1, legShare)
            : leg
              ? (leftKm / cruising) * 60
              : telemetry.navigationTime / 60
  // The badge is the *forecast*: the arrival we work out against the due time, as the game's own task page words it
  // (`+1 h 23 min` beside a stop, the arrival it simulates less the one planned), never the clock now (owner,
  // 2026-12-06: "这个正晚点是预计正晚点，而不是当前时间是正点还是晚点"). Both sides are the game's minutes
  // (`gameTime`), never the cab's clock. Measured against the game in the cab the same day: standing at the origin
  // 168 minutes read `+2 h 48 min`, then driving a little took it to `+2 h 40 min` — the formula above, to the minute.
  // The save's own `departure_time` is empty in the minutes after the coach takes its passengers on and before it
  // pulls out, so the leg's due is the game's planned arrival for that stage (`bus_job`'s
  // `destination_stop.arrival_time.planned`), which its own task page already shows.
  //
  // The planned arrival comes first, the save's own stage time second: the save works its due out of the
  // *actual* departure (`departure_time.actual` + the stage's minutes), so every minute spent boarding turns into
  // a minute the due moves and the lateness stays at ~0 (owner, 2026-12-06 18:20, stage 5/9 Bastia→Livorno: the
  // game's task page said `+2 h 45 min` beside `23:00`, the cab said `01:40` — `01:40` was 22:40 actual departure
  // + 26 h, while the game's `23:00` is `planned[4]` = 277860).
  const due =
    (coach.stageArrival && coach.stageArrival > 0 ? coach.stageArrival : null) ??
    leg?.due ??
    (job && job.deliveryTime > 0 ? job.deliveryTime : null)
  const etaGame = now + left
  const diff = due !== null ? Math.round(etaGame) - due : null
  const remaining = formatTripDistance(leftKm * 1000, text.decimal, mph)
  const eta = formatGameTime(Math.round(etaGame))
  const arriveBy = due !== null ? formatDeadline(due, now, text.days) : '—'
  const target = leg
    ? leg.targetName || stopName(leg.target)
    : job
      ? job.destinationCompany || job.destinationCity
      : ''
  const from = leg ? [leg.sourceName || stopName(leg.source), leg.targetName || stopName(leg.target)] : []

  return (
    <section
      className="app-panel tt-app"
      aria-label={text.apps.timetable}
      data-tt-now={Math.round(now)}
      data-tt-due={due ?? -1}
      data-tt-left={Math.round(left)}
      data-tt-navkm={navKm === null ? -1 : Math.round(navKm)}
      data-tt-routekm={routeKm === null ? -1 : Math.round(routeKm)}
      data-tt-navtime={Math.round(telemetry.navigationTime)}
      data-tt-speed={Math.round(telemetry.speed)}
      data-tt-legratio={legShare == null ? -1 : Number(legShare.toFixed(3))}
      data-tt-share={Number(leftShare.toFixed(3))}
      data-tt-ferry={Math.round(ferryJump)}
      data-tt-driven={Math.round(drivenKm * 10) / 10}
      data-tt-segkm={Math.round(segKm)}
      data-tt-gameleft={Math.round(gameLeft)}
      data-tt-stagetime={leg ? Math.round(leg.stageTime) : -1}
    >
      <header className="tt-head">
        <p className="tt-kicker">{words.stage(coach.currentStage + 1, coach.stageCount)}</p>
        <h2 className="tt-title">{target || text.apps.timetable}</h2>
        {from[0] && from[1] ? (
          <p className="tt-route">
            {from[0]} <span aria-hidden>→</span> {from[1]}
          </p>
        ) : null}
      </header>

      <div className="tt-grid">
        <div className="tt-card">
          <p className="tt-label">{words.remaining}</p>
          <p className="tt-value">{remaining}</p>
          <p className="tt-sub">{formatTripTime(left, text)}</p>
        </div>
        <div className="tt-card">
          <p className="tt-label">{words.eta}</p>
          <p className="tt-value">{eta}</p>
          <p className="tt-sub">{words.nextStop}</p>
        </div>
        <div className="tt-card">
          <p className="tt-label">{words.arriveBy}</p>
          <p className="tt-value">{arriveBy}</p>
          <p className="tt-sub">{words.stopTimes(coach.stageCount)}</p>
        </div>
      </div>

      {/* The forecast's words: late when the arrival we work out misses the due time, early when it beats it, on
          time otherwise; the game's own task page words early stops the same way (`-31 min` in green). */}
      <p
        className={`tt-status ${
          diff === null ? 'unknown' : diff > 0 ? 'late' : diff < 0 ? 'early' : 'good'
        }`}
      >
        {diff === null
          ? words.noDeadline
          : diff > 0
            ? words.late(diff)
            : diff < 0
              ? words.early(-diff)
              : words.onTime}
      </p>

      {/* The itinerary's legs: those behind in green, this one lit, the rest to come. */}
      <div className="tt-legs" aria-hidden>
        {Array.from({ length: coach.stageCount }, (_, index) => (
          <span
            key={index}
            className={`tt-leg ${index < coach.currentStage ? 'done' : index === coach.currentStage ? 'current' : ''}`}
          >
            {index + 1}
          </span>
        ))}
      </div>
    </section>
  )
}

/** A stop as the game names it (`bus_stop.city.marseille`): its last part, as words. */
function stopName(stop: string): string {
  const name = stop.split('.').filter(Boolean).pop() ?? ''
  return name
    .split(/[_\s]+/)
    .filter(Boolean)
    .map((word) => word.charAt(0).toUpperCase() + word.slice(1))
    .join(' ')
}

/** A clock, in the page's own greys: the empty timetable's mark. */
function ClockMark() {
  return (
    <svg className="tt-mark" viewBox="0 0 64 64" aria-hidden>
      <circle cx="32" cy="32" r="22" fill="none" stroke="currentColor" strokeWidth="4" />
      <path d="M32 20v12l9 6" fill="none" stroke="currentColor" strokeWidth="4" strokeLinecap="round" />
    </svg>
  )
}
