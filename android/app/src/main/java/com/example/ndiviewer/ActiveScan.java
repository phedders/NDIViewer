package com.example.ndiviewer;

import java.net.Inet4Address;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.InterfaceAddress;
import java.net.NetworkInterface;
import java.net.Socket;
import java.util.ArrayList;
import java.util.Collections;
import java.util.Comparator;
import java.util.Enumeration;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * Active local IPv4 scan for unicast NDI devices (TCP 5960/5961) and NDI
 * Discovery Servers (TCP 5959). No root or third-party tools are required.
 */
final class ActiveScan {
    private static final int NDI_DISCOVERY = 5960;
    private static final int NDI_STREAM = 5961;
    private static final int NDI_SERVER = 5959;
    private static final int MAX_HOSTS = 2048;

    interface Listener {
        void onProgress(int scanned, int total, int ndiHosts, int servers);

        void onComplete(Result result);

        void onError(String message);
    }

    static final class Host {
        final String ip;
        final boolean ndiDiscovery;
        final boolean ndiStream;
        final boolean discoveryServer;

        Host(String ip, boolean ndiDiscovery, boolean ndiStream, boolean discoveryServer) {
            this.ip = ip;
            this.ndiDiscovery = ndiDiscovery;
            this.ndiStream = ndiStream;
            this.discoveryServer = discoveryServer;
        }

        boolean isNdiDevice() {
            return ndiDiscovery || ndiStream;
        }

        String ports() {
            List<String> ports = new ArrayList<>();
            if (ndiDiscovery) {
                ports.add(String.valueOf(NDI_DISCOVERY));
            }
            if (ndiStream) {
                ports.add(String.valueOf(NDI_STREAM));
            }
            if (discoveryServer) {
                ports.add(String.valueOf(NDI_SERVER));
            }
            return join(ports, ", ");
        }
    }

    static final class Result {
        final List<String> networks = new ArrayList<>();
        final List<Host> hosts = new ArrayList<>();
        int scanned;
        int total;
        boolean cancelled;
    }

    private static final Object LOCK = new Object();
    private static volatile Thread worker;
    private static volatile AtomicBoolean cancel;

    private ActiveScan() {
    }

    static void start(Listener listener) {
        synchronized (LOCK) {
            if (worker != null && worker.isAlive()) {
                return;
            }
            AtomicBoolean stop = new AtomicBoolean(false);
            cancel = stop;
            worker = new Thread(() -> run(stop, listener), "ndi-active-scan");
            worker.start();
        }
    }

    static void cancel() {
        AtomicBoolean stop = cancel;
        if (stop != null) {
            stop.set(true);
        }
    }

    private static void run(AtomicBoolean stop, Listener listener) {
        ExecutorService pool = null;
        try {
            List<Network> networks = localNetworks();
            if (networks.isEmpty()) {
                listener.onError("No local IPv4 networks found");
                return;
            }
            List<String> hosts = hostList(networks);
            Result result = new Result();
            for (Network network : networks) {
                result.networks.add(network.label);
            }
            result.total = hosts.size();
            listener.onProgress(0, result.total, 0, 0);

            final List<Host> found = Collections.synchronizedList(new ArrayList<>());
            final AtomicInteger done = new AtomicInteger();
            final AtomicInteger ndi = new AtomicInteger();
            final AtomicInteger servers = new AtomicInteger();
            final int total = hosts.size();
            int threads = Math.max(4, Math.min(48, total));
            pool = Executors.newFixedThreadPool(threads);
            List<Future<?>> futures = new ArrayList<>();

            for (String ip : hosts) {
                futures.add(pool.submit(() -> {
                    if (stop.get()) {
                        return;
                    }
                    Host host = probe(ip);
                    if (host.isNdiDevice()) {
                        ndi.incrementAndGet();
                    }
                    if (host.discoveryServer) {
                        servers.incrementAndGet();
                    }
                    found.add(host);
                    int completed = done.incrementAndGet();
                    if (completed == total || completed % 8 == 0) {
                        listener.onProgress(completed, total,
                                ndi.get(), servers.get());
                    }
                }));
            }

            for (Future<?> future : futures) {
                future.get();
            }
            pool.shutdownNow();
            pool = null;

            result.scanned = done.get();
            result.cancelled = stop.get() || result.scanned < total;
            result.hosts.addAll(found);
            Collections.sort(result.hosts, new Comparator<Host>() {
                @Override
                public int compare(Host left, Host right) {
                    return ipKey(left.ip).compareTo(ipKey(right.ip));
                }
            });
            listener.onComplete(result);
        } catch (Throwable error) {
            String message = error.getMessage();
            if (message == null || message.isEmpty()) {
                message = error.getClass().getSimpleName();
            }
            listener.onError(message);
        } finally {
            if (pool != null) {
                pool.shutdownNow();
            }
            synchronized (LOCK) {
                if (worker == Thread.currentThread()) {
                    worker = null;
                }
            }
        }
    }

    private static Host probe(String ip) {
        boolean ndiDiscovery = canConnect(ip, NDI_DISCOVERY);
        boolean ndiStream = canConnect(ip, NDI_STREAM);
        boolean server = canConnect(ip, NDI_SERVER);
        return new Host(ip, ndiDiscovery, ndiStream, server);
    }

    private static boolean canConnect(String ip, int port) {
        Socket socket = new Socket();
        try {
            socket.connect(new InetSocketAddress(ip, port), 150);
            return true;
        } catch (Throwable ignored) {
            return false;
        } finally {
            try {
                socket.close();
            } catch (Throwable ignored) {
            }
        }
    }

    private static List<String> hostList(List<Network> networks) {
        Set<Long> hosts = new LinkedHashSet<>();
        for (Network network : networks) {
            long base = network.network;
            long broadcast = base | (~network.mask & 0xffffffffL);
            if (network.prefix >= 31) {
                hosts.add(base);
                if (network.prefix == 31) {
                    hosts.add(broadcast);
                }
            } else {
                for (long value = base + 1; value < broadcast; value++) {
                    hosts.add(value);
                    if (hosts.size() >= MAX_HOSTS) {
                        break;
                    }
                }
            }
            if (hosts.size() >= MAX_HOSTS) {
                break;
            }
        }
        hosts.add(0x7f000001L); // local discovery server, if any
        List<String> result = new ArrayList<>();
        for (long value : hosts) {
            if (result.size() >= MAX_HOSTS) {
                break;
            }
            result.add(intToIp(value));
        }
        return result;
    }

    private static List<Network> localNetworks() throws Exception {
        Map<Long, Network> networks = new LinkedHashMap<>();
        Enumeration<NetworkInterface> interfaces = NetworkInterface.getNetworkInterfaces();
        if (interfaces != null) {
            while (interfaces.hasMoreElements()) {
                NetworkInterface networkInterface = interfaces.nextElement();
                try {
                    if (!networkInterface.isUp() || networkInterface.isLoopback()) {
                        continue;
                    }
                } catch (Throwable ignored) {
                    continue;
                }
                for (InterfaceAddress interfaceAddress : networkInterface.getInterfaceAddresses()) {
                    InetAddress address = interfaceAddress.getAddress();
                    if (!(address instanceof Inet4Address)
                            || address.isLoopbackAddress()
                            || address.isLinkLocalAddress()
                            || address.isMulticastAddress()) {
                        continue;
                    }
                    int prefix = interfaceAddress.getNetworkPrefixLength();
                    if (prefix <= 0 || prefix > 32) {
                        prefix = 24;
                    }
                    int scanPrefix = Math.max(prefix, 24);
                    long ip = ipToInt(address.getHostAddress());
                    long mask = prefixMask(scanPrefix);
                    long network = ip & mask;
                    long key = (network << 8) | scanPrefix;
                    if (!networks.containsKey(key)) {
                        networks.put(key, new Network(
                                networkInterface.getName(), network, mask,
                                scanPrefix, intToIp(network) + "/" + scanPrefix));
                    }
                }
            }
        }
        return new ArrayList<>(networks.values());
    }

    private static final class Network {
        final String name;
        final long network;
        final long mask;
        final int prefix;
        final String label;

        Network(String name, long network, long mask, int prefix, String label) {
            this.name = name;
            this.network = network;
            this.mask = mask;
            this.prefix = prefix;
            this.label = label;
        }
    }

    private static long prefixMask(int prefix) {
        if (prefix <= 0) {
            return 0;
        }
        return (0xffffffffL << (32 - prefix)) & 0xffffffffL;
    }

    private static long ipToInt(String ip) {
        String[] parts = ip.split("\\.");
        if (parts.length != 4) {
            return 0;
        }
        try {
            return ((long) Integer.parseInt(parts[0]) << 24)
                    | ((long) Integer.parseInt(parts[1]) << 16)
                    | ((long) Integer.parseInt(parts[2]) << 8)
                    | (long) Integer.parseInt(parts[3]);
        } catch (Throwable ignored) {
            return 0;
        }
    }

    private static String intToIp(long value) {
        return ((value >> 24) & 0xff) + "."
                + ((value >> 16) & 0xff) + "."
                + ((value >> 8) & 0xff) + "."
                + (value & 0xff);
    }

    private static String ipKey(String ip) {
        long value = ipToInt(ip);
        return String.format(java.util.Locale.US, "%010d", value);
    }

    private static String join(List<String> values, String separator) {
        StringBuilder out = new StringBuilder();
        for (String value : values) {
            if (out.length() > 0) {
                out.append(separator);
            }
            out.append(value);
        }
        return out.toString();
    }
}
