import assert from "node:assert/strict";
import test from "node:test";
import { onceLabel, readSchedule, presetSchedule, zoneSuffix } from "../src/lib/routineSchedule.ts";

const clock = time => new Date("2000-01-01T"+time+":00Z").toLocaleTimeString([], {timeZone:"UTC",hour:"numeric",minute:"2-digit"});

test("Common calendar schedules show the time and day", () => {
  for (const [cron, preset, label] of [
    ["39 19 28 11 *", "custom", "Every year on Nov 28 at 19:39"],
    ["@hourly", "hourly", "Every hour"],
    ["@daily", "daily", "Daily at 00:00"],
    ["05 18 * * *", "daily", "Daily at 18:05"],
    ["0 9 * * 1-5", "weekdays", "Weekdays at 09:00"],
    ["15 4 * * 7", "weekly", "Every Sunday at 04:15"],
    ["0 */6 * * *", "custom", "Every 6 hours"],
    ["@every 2.05h", "custom", "Every 2.05 hours"],
    ["@every 2h30m", "custom", "Every 2 hours 30 minutes"],
    ["*/15 * * * *", "custom", "Every 15 minutes"],
    ["0 9 1 * *", "custom", "Monthly on day 1 at 09:00"],
    ["@every 15m", "custom", "Every 15 minutes"],
  ]) {
    assert.equal(readSchedule(cron).preset, preset);
    const expected = label.replace(/\d{2}:\d{2}$/, time => clock(time)).replace("Nov 28", new Date(Date.UTC(2000,10,28)).toLocaleDateString([], {month:"short",day:"numeric",timeZone:"UTC"}));
    assert.equal(readSchedule(cron).label, expected);
  }
});

test("Schedules outside a preset retain their full expression", () => {
  for (const cron of ["0 9 1 * 1", "0 9 * 3 1-5", "0 */5 * * *", "5,15 9 * * 3"]) {
    assert.equal(readSchedule(cron).preset, "custom");
    assert.equal(readSchedule(cron).label, cron);
  }
});

test("Preset choices round-trip through the stored cron", () => {
  for (const preset of ["hourly", "daily", "weekdays", "weekly"]) {
    const saved = presetSchedule(preset, "23:07", 6);
    const decoded = readSchedule(saved);
    assert.equal(decoded.preset, preset);
    if (preset !== "hourly") assert.equal(decoded.time, "23:07");
    if (preset === "weekly") assert.equal(decoded.day, 6);
  }
  assert.equal(presetSchedule("daily", "", 1), "");
});

test("Schedule labels distinguish server zones even when their offsets agree", () => {
  const browserZone = "America/New_York";
  assert.equal(zoneSuffix("America/New_York", browserZone), "");
  assert.equal(zoneSuffix("US/Eastern", browserZone), "");
  const abbrev = new Intl.DateTimeFormat([], {timeZone:"America/Bogota",timeZoneName:"short"}).formatToParts().find(p=>p.type==="timeZoneName").value;
  assert.equal(zoneSuffix("America/Bogota", browserZone), ` (${abbrev})`);
  assert.equal(zoneSuffix("Server local time", browserZone), " (Server local time)");
  assert.equal(zoneSuffix("", browserZone), "");
});

test("Once preserves a local date and minute in Settings", () => {
  const schedule = presetSchedule("once", "19:37", 1, "2026-11-28");
  assert.equal(schedule, "@once 2026-11-28T19:37");
  const parsed = readSchedule(schedule);
  assert.ok(parsed.label.endsWith(" at "+clock("19:37")));
  assert.equal(presetSchedule(parsed.preset, parsed.time, parsed.day, parsed.date), schedule);
  assert.equal(presetSchedule("once", "", 1, parsed.date), "");
  assert.equal(presetSchedule("once", parsed.time, 1), "");
});

test("Once uses the reader's calendar across daylight saving and year boundaries", () => {
  for (const [now, next] of [
    [new Date(2026,2,7,22), new Date(2026,2,8,8)],
    [new Date(2026,11,31,23), new Date(2027,0,1,0,30)],
  ]) {
    assert.equal(onceLabel(next.toISOString(), now), "Once, tomorrow at " +
      next.toLocaleTimeString([], {hour:"numeric",minute:"2-digit"}));
  }
});

test("A monthly rule keeps its calendar day when the viewer is a day behind", () => {
  const march = readSchedule("0 0 1 * *", "2027-03-01T00:00:00Z");
  const april = readSchedule("0 0 1 * *", "2027-04-01T00:00:00Z");
  assert.equal(march.label, "Monthly on day 1 at " + clock("00:00"));
  assert.equal(march.label, april.label);
  assert.equal(readSchedule("0 9 * * 01").label, "Every Monday at " + clock("09:00"));
});
