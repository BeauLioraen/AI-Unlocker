/* AI Unlocker paid Antigravity VS Code proxy */
{
    const aiuFs = require('node:fs');
    const aiuPath = require('node:path');
    const aiuOs = require('node:os');
    const aiuCp = require('node:child_process');

    const aiuReadAgVscodePort = () => {
        try {
            const xdg = process.env.XDG_DATA_HOME;
            const base = (xdg && xdg.trim()) ? xdg : aiuPath.join(aiuOs.homedir(), '.local', 'share');
            const dir = aiuPath.join(base, 'agunlocker');
            const markerPath = aiuPath.join(dir, 'paid-linux-apps.json');
            if (!aiuFs.existsSync(markerPath)) return null;
            const data = JSON.parse(aiuFs.readFileSync(markerPath, 'utf8'));
            if (!data || !Array.isArray(data.apps) || !data.apps.includes('antigravity-vscode')) {
                return null;
            }
            const portPath = aiuPath.join(dir, 'paid_proxy_port');
            if (aiuFs.existsSync(portPath)) {
                const parsed = Number(aiuFs.readFileSync(portPath, 'utf8').trim());
                if (Number.isInteger(parsed) && parsed >= 1 && parsed <= 65535) {
                    return parsed;
                }
            }
            return 53130;
        } catch (_) {
            return null;
        }
    };

    const aiuIsAntigravityBackend = cmd => {
        if (typeof cmd !== 'string' || !cmd.trim()) return false;
        const norm = cmd.replace(/\\/g, '/').toLowerCase();
        const base = aiuPath.posix.basename(norm);
        if (base === 'agy' || base.startsWith('language_server')) {
            if (
                norm.includes('/.gemini/bin/')
                || norm.includes('/extensions/google.google-antigravity-')
                || norm.includes('/.vscode')
                || norm.includes('/antigravity')
                || base === 'agy'
            ) {
                return true;
            }
        }
        return false;
    };

    const aiuApplyAgProxyEnv = (options, port) => {
        const proxy = 'http://127.0.0.1:' + port;
        const nextOpts = options && typeof options === 'object' ? Object.assign({}, options) : {};
        const nextEnv = Object.assign({}, nextOpts.env || process.env);
        nextEnv.AG_LS_PROXY = proxy;
        nextOpts.env = nextEnv;
        return nextOpts;
    };

    const aiuWrapAgSpawn = orig => {
        const wrapped = function (command, args, options) {
            if (!aiuIsAntigravityBackend(command)) {
                return orig.apply(this, arguments);
            }
            const port = aiuReadAgVscodePort();
            if (port === null) {
                return orig.apply(this, arguments);
            }
            if (Array.isArray(args)) {
                return orig.call(this, command, args, aiuApplyAgProxyEnv(options, port));
            }
            if (args && typeof args === 'object') {
                return orig.call(this, command, aiuApplyAgProxyEnv(args, port));
            }
            if (args === undefined) {
                return orig.call(this, command, [], aiuApplyAgProxyEnv(options, port));
            }
            return orig.call(this, command, args, aiuApplyAgProxyEnv(options, port));
        };
        Object.defineProperty(wrapped, '__aiuAgVscodeWrapped', { value: true });
        return wrapped;
    };

    if (aiuCp && typeof aiuCp.spawn === 'function' && !aiuCp.spawn.__aiuAgVscodeWrapped) {
        aiuCp.spawn = aiuWrapAgSpawn(aiuCp.spawn);
    }
    if (aiuCp && typeof aiuCp.spawnSync === 'function' && !aiuCp.spawnSync.__aiuAgVscodeWrapped) {
        aiuCp.spawnSync = aiuWrapAgSpawn(aiuCp.spawnSync);
    }
}
/* End AI Unlocker paid Antigravity VS Code proxy */
