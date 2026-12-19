import test from 'node:test';
import assert from 'node:assert/strict';
import { signalReading, signalMetricForLabel } from '../web/signal-metrics.js';
import { serving } from '../web/datad-models.js';
import { batteryPower } from '../web/battery-metrics.js';

test('reference bands have explicit inclusive boundaries', () => {
  for (const [metric, cuts] of [['rsrp', [-100, -90, -80]], ['rsrq', [-20, -15, -10]], ['sinr', [0, 13, 20]]]) {
    for (let i = 0; i < cuts.length; i++) {
      assert.equal(signalReading(metric, cuts[i]).grade, i + 1);
      assert.equal(signalReading(metric, cuts[i] - .01).grade, i);
    }
  }
});
test('missing, invalid, compound and out-of-domain data never become valid zero', () => {
  for (const metric of ['rsrp','rsrq','sinr','rssi']) {
    for (const raw of [null, undefined, '', ' ', false, true, [], {}, NaN, Infinity, '—', '-90 / -80', 'abc -90', 1000, -1000]) assert.equal(signalReading(metric, raw), null);
  }
  assert.equal(signalReading('rsrp', 0), null);
  assert.equal(signalReading('sinr', 0).value, 0);
  assert.equal(signalReading('rsrp', '−99.5 dBm').value, -99.5);
  assert.equal(signalReading('rsrp', '-90 dB'), null);
  assert.equal(signalReading('sinr', '10 dBm'), null);
});
test('RSSI only grades power, never claims signal quality', () => {
  for (const n of [-130,-90,-40]) {
    assert.equal(signalReading('rssi', n).grade, null);
    assert.equal(signalReading('rssi', n).color, 'power');
  }
  assert.equal(signalReading('rsrp', -156).percent, 0);
  assert.equal(signalReading('rsrp', -31).percent, 100);
});
test('receive metric recognition does not grade unrelated radio fields', () => {
  assert.equal(signalMetricForLabel('SS-RSRP'), 'rsrp');
  assert.equal(signalMetricForLabel('SNR（信令）'), 'sinr');
  for (const label of ['PCI', 'MCS', 'PUSCH 功率', 'Tx antenna', '功率上限']) assert.equal(signalMetricForLabel(label), null);
});
test('serving cell keeps LTE tracking area and invalid measurements separate from NR residue', () => {
  const cell = serving({net:{type:'LTE', lte_tac:123, nr_tac:456, lte_snr:false, lte_rsrq:[]}});
  assert.equal(cell.tac, 123);
  assert.equal(cell.sinr, null);
  assert.equal(cell.rsrq, null);
});
test('battery net power respects micro-units, discharge sign, zero and missing readings', () => {
  assert.equal(batteryPower({bat_uv:4000000, bat_ua:500000}), 2);
  assert.equal(batteryPower({bat_uv:'4000000', bat_ua:'-500000'}), -2);
  assert.equal(batteryPower({bat_uv:4000000, bat_ua:0}), 0);
  for (const raw of [null, undefined, '', false, Infinity]) assert.equal(batteryPower({bat_uv:4000000, bat_ua:raw}), null);
  assert.equal(batteryPower({bat_uv:0, bat_ua:500000}), null);
  assert.equal(batteryPower({chg_uv:5000000, chg_ua:500000}), null);
});
