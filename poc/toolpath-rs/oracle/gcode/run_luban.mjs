// Runs the repository's own GcodeGenerator.js (import line stripped, constants inlined) and re-creates the header block
// of src/server/services/task-manager/workers/generateGcode.js (copied, with the date and version lines left out).
import fs from 'fs';
const [root, here, oracle] = process.argv.slice(2);
let src = fs.readFileSync(`${root}/src/server/lib/GcodeGenerator/GcodeGenerator.js`, 'utf8')
    .replace(/^import .*$/m, "const HEAD_CNC = 'cnc', HEAD_LASER = 'laser', HEAD_PRINTING = '3dp';")
    .replace('export default GcodeGenerator;', 'export { GcodeGenerator };');
fs.writeFileSync(`${here}/_gen.mjs`, src);
const { GcodeGenerator } = await import(`${here}/_gen.mjs`);
const items = JSON.parse(fs.readFileSync(`${here}/manifest.json`, 'utf8'));
for (const it of items) {
    const obj = JSON.parse(fs.readFileSync(`${oracle}/${it.input}`, 'utf8'));
    obj.positionX = it.positionX; obj.positionY = it.positionY; obj.rotationB = it.rotationB;
    const g = new GcodeGenerator(); const cfg = it.gcodeConfig;
    let lines;
    if (it.headType === 'laser') lines = it.flavor === 'grbl' ? g.parseAsGrblLaser(obj, cfg) : g.parseAsLaser(obj, cfg);
    else lines = g.parseAsCNC(obj, cfg);
    const body = lines.join('\n');
    const bb = JSON.parse(JSON.stringify(obj.boundingBox));
    const { positionX = 0, positionY = 0, rotationB = 0 } = obj;
    bb.max.x += positionX; bb.min.x += positionX; bb.max.y += positionY; bb.min.y += positionY; bb.max.b += rotationB; bb.min.b += rotationB;
    let estimatedTime = cfg.multiPassEnabled ? obj.estimatedTime * cfg.multiPasses : obj.estimatedTime;
    const renderMethod = cfg.movementMode === 'greyscale-dot' ? 'point' : 'line';
    const maxPowerNumber = it.flavor === 'grbl' ? 1000 : 255;
    const maxPower = (cfg.fixedPowerEnabled ? cfg.fixedPower : 100) / 100 * maxPowerNumber;
    const power = cfg.fixedPowerEnabled ? cfg.fixedPower : 0;
    let fileTotalLines = lines.length;
    let head = ';Header Start\n' + `;header_type: ${it.headType}\n` + `;tool_head: ${it.toolHead}\n` + `;machine: ${it.series}\n`
        + `;gcode_flavor: ${it.flavor}\n` + `;renderMethod: ${renderMethod}\n` + `;max_power: ${maxPower}\n` + ';file_total_lines: fileTotalLines\n'
        + `;estimated_time(s): ${estimatedTime}\n` + `;is_rotate: ${obj.isRotate}\n` + `;diameter: ${obj.diameter}\n`
        + `;max_x(mm): ${bb.max.x}\n` + `;max_y(mm): ${bb.max.y}\n` + `;max_z(mm): ${bb.max.z}\n` + `;max_b(mm): ${bb.max.b}\n`
        + `;min_x(mm): ${bb.min.x}\n` + `;min_y(mm): ${bb.min.y}\n` + `;min_b(mm): ${bb.min.b}\n` + `;min_z(mm): ${bb.min.z}\n`
        + `;work_speed(mm/minute): ${cfg.workSpeed}\n` + `;jog_speed(mm/minute): ${cfg.jogSpeed}\n` + `;power(%): ${power}\n`
        + `;work_size_x: ${it.size.x}\n` + `;work_size_y: ${it.size.y}\n` + `;origin: ${it.origin}\n`;
    const hg = [`;thumbnail: ${it.thumbnail}`, ';Header End'];
    head += hg.join('\n');
    fileTotalLines += head.split('\n').length - 1 + 3; // +3: the version, date and blank lines that are left out of the comparison but counted by Luban
    head = head.replace(/fileTotalLines/g, fileTotalLines);
    fs.writeFileSync(`${here}/expected/${it.name}.txt`, head + '\n' + body);
}
fs.unlinkSync(`${here}/_gen.mjs`);
