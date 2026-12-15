/* Antigravity Proxy IDE bootstrap (macOS) */
import { app as agpApp, session as agpSession } from 'electron';
import { existsSync as agpExists, readFileSync as agpRead, watchFile as agpWatch, unwatchFile as agpUnwatch } from 'node:fs';
import { homedir as agpHome } from 'node:os';
import { join as agpJoin } from 'node:path';

{
    const directory = process.env.AG_PROXY_DATA_DIR || agpJoin(agpHome(), 'Library', 'Application Support', 'AGProxy');
    const marker = agpJoin(directory, 'ide-proxy-enabled');
    if (agpExists(marker)) {
        let port = 53129;
        const portFile = agpJoin(directory, 'proxy_port');
        try {
            const saved = Number(agpRead(portFile, 'utf8').trim());
            if (Number.isInteger(saved) && saved >= 1 && saved <= 65535) port = saved;
        } catch (error) {
            if (error.code !== 'ENOENT') console.error('AGProxy: could not read proxy port', error);
        }
        const proxy = 'http://127.0.0.1:' + port;
        const environment = {
            HTTP_PROXY: proxy,
            HTTPS_PROXY: proxy,
            ALL_PROXY: proxy,
            http_proxy: proxy,
            https_proxy: proxy,
            all_proxy: proxy,
            AG_LS_PROXY: proxy,
            NO_PROXY: 'localhost,127.0.0.1,::1',
            no_proxy: 'localhost,127.0.0.1,::1',
            NODE_USE_ENV_PROXY: '1',
        };
        const previous = Object.entries(environment).map(([key, value]) => {
            const before = process.env[key];
            process.env[key] = value;
            return [key, before, value];
        });
        const switches = ['proxy-server', 'proxy-bypass-list', 'no-proxy-server', 'proxy-pac-url', 'proxy-auto-detect', 'disable-quic', 'host-resolver-rules'];
        const original = new Map(
            switches.filter(key => agpApp.commandLine.hasSwitch(key))
                .map(key => [key, agpApp.commandLine.getSwitchValue(key)])
        );
        for (const key of switches) agpApp.commandLine.removeSwitch(key);
        agpApp.commandLine.appendSwitch('proxy-server', proxy);
        agpApp.commandLine.appendSwitch('disable-quic');
        agpApp.commandLine.appendSwitch('host-resolver-rules', 'MAP * ~NOTFOUND, EXCLUDE localhost, EXCLUDE 127.0.0.1');

        const proxyCfg = { mode: 'fixed_servers', proxyRules: proxy, proxyBypassRules: '<local>' };
        const restoreProxy = new Map();
        const protect = (owner, closeConnections) => {
            if (!agpExists(marker) || restoreProxy.has(owner) || typeof owner.setProxy !== 'function') return;
            const setProxy = owner.setProxy;
            let previousConfiguration;
            const setManagedProxy = configuration => {
                previousConfiguration = configuration;
                return setProxy.call(owner, proxyCfg);
            };
            owner.setProxy = setManagedProxy;
            restoreProxy.set(owner, async fallback => {
                if (owner.setProxy === setManagedProxy) owner.setProxy = setProxy;
                const prev = previousConfiguration?.proxyRules === proxy ? undefined : previousConfiguration;
                await setProxy.call(owner, prev || fallback);
                if (closeConnections) await owner.closeAllConnections();
            });
        };
        const created = entry => protect(entry, true);
        protect(agpApp, false);
        agpApp.on('session-created', created);
        agpApp.whenReady().then(() => created(agpSession.defaultSession))
            .catch(error => console.error('AGProxy: could not configure default session', error));

        const restore = () => {
            if (agpExists(marker)) return;
            agpUnwatch(marker, restore);
            agpApp.removeListener('session-created', created);
            for (const [key, before, value] of previous) {
                if (process.env[key] !== value) continue;
                if (before === undefined) delete process.env[key];
                else process.env[key] = before;
            }
            for (const key of switches) {
                agpApp.commandLine.removeSwitch(key);
                if (original.has(key)) agpApp.commandLine.appendSwitch(key, original.get(key));
            }
            const config = original.has('no-proxy-server') ? { mode: 'direct' }
                : original.has('proxy-pac-url') ? { mode: 'pac_script', pacScript: original.get('proxy-pac-url') }
                : original.has('proxy-server') ? {
                    mode: 'fixed_servers',
                    proxyRules: original.get('proxy-server'),
                    proxyBypassRules: original.get('proxy-bypass-list') || '',
                } : { mode: original.has('proxy-auto-detect') ? 'auto_detect' : 'system' };
            agpApp.whenReady().then(async () => {
                await Promise.all([...restoreProxy.values()].map(reset => reset(config)));
            }).catch(error => console.error('AGProxy: could not restore IDE proxy settings', error));
        };
        agpWatch(marker, { persistent: false, interval: 500 }, restore);
    }
}
/* End Antigravity Proxy IDE bootstrap */
