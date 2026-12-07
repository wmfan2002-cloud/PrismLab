using System;
using System.Diagnostics;
using System.IO;
using System.Net;
using System.Net.Sockets;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

namespace PrismLab.Launcher.Tests {
    public static class WindowsArguments {
        [DllImport("shell32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern IntPtr CommandLineToArgvW(string command, out int count);
        [DllImport("kernel32.dll")] private static extern IntPtr LocalFree(IntPtr memory);
        public static string[] Parse(string command) {
            int count;
            IntPtr memory = CommandLineToArgvW(command, out count);
            if (memory == IntPtr.Zero) throw new System.ComponentModel.Win32Exception();
            try {
                var values = new string[count];
                for (int index = 0; index < count; index++)
                    values[index] = Marshal.PtrToStringUni(Marshal.ReadIntPtr(memory, index * IntPtr.Size));
                return values;
            } finally { LocalFree(memory); }
        }
    }

    // Contains only a fixture-created caller. Never assigns an existing process.
    public sealed class CallerJob : IDisposable {
        [StructLayout(LayoutKind.Sequential)] private struct BasicLimit {
            public long ProcessTime, JobTime;
            public uint Flags;
            public UIntPtr MinimumWorkingSet, MaximumWorkingSet;
            public uint ActiveProcessLimit;
            public UIntPtr Affinity;
            public uint PriorityClass, SchedulingClass;
        }
        [StructLayout(LayoutKind.Sequential)] private struct IoCounters {
            public ulong ReadOperations, WriteOperations, OtherOperations, ReadBytes, WriteBytes, OtherBytes;
        }
        [StructLayout(LayoutKind.Sequential)] private struct ExtendedLimit {
            public BasicLimit Basic;
            public IoCounters Io;
            public UIntPtr ProcessMemory, JobMemory, PeakProcessMemory, PeakJobMemory;
        }
        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern IntPtr CreateJobObjectW(IntPtr attributes, string name);
        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool SetInformationJobObject(IntPtr job, int type, ref ExtendedLimit info, uint size);
        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool AssignProcessToJobObject(IntPtr job, IntPtr process);
        [DllImport("kernel32.dll")] private static extern bool CloseHandle(IntPtr handle);
        private IntPtr handle;
        public CallerJob() {
            handle = CreateJobObjectW(IntPtr.Zero, null);
            if (handle == IntPtr.Zero) throw new System.ComponentModel.Win32Exception();
            var limits = new ExtendedLimit();
            limits.Basic.Flags = 0x00002000; // JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            if (!SetInformationJobObject(handle, 9, ref limits, (uint)Marshal.SizeOf<ExtendedLimit>())) {
                var error = new System.ComponentModel.Win32Exception(); Dispose(); throw error;
            }
        }
        public void Assign(Process fixtureCaller) {
            if (!AssignProcessToJobObject(handle, fixtureCaller.Handle)) throw new System.ComponentModel.Win32Exception();
        }
        public void Dispose() { if (handle != IntPtr.Zero) { CloseHandle(handle); handle = IntPtr.Zero; } }
    }

    public sealed class LocalHttp : IDisposable {
        private readonly TcpListener listener;
        private readonly Thread thread;
        private readonly string body;
        private readonly int status;
        private readonly string location;
        private volatile bool stopped;
        private int requests;
        public int Port { get; private set; }
        public int Requests { get { return Volatile.Read(ref requests); } }
        public LocalHttp(string body, int status = 200, string location = null) {
            this.body = body; this.status = status; this.location = location;
            listener = new TcpListener(IPAddress.Loopback, 0); listener.Start();
            Port = ((IPEndPoint)listener.LocalEndpoint).Port;
            thread = new Thread(Serve) { IsBackground = true }; thread.Start();
        }
        private void Serve() {
            while (!stopped) {
                try {
                    using (var client = listener.AcceptTcpClient()) {
                        client.ReceiveTimeout = 3000;
                        using (var stream = client.GetStream()) {
                            var request = new StringBuilder();
                            while (request.Length < 32768) {
                                int value = stream.ReadByte(); if (value < 0) break;
                                request.Append((char)value);
                                if (request.Length >= 4 && request.ToString(request.Length - 4, 4) == "\r\n\r\n") break;
                            }
                            Interlocked.Increment(ref requests);
                            string headers = "HTTP/1.1 " + status + " Fixture\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: " + Encoding.UTF8.GetByteCount(body) + "\r\n";
                            if (location != null) headers += "Location: " + location + "\r\n";
                            byte[] response = Encoding.UTF8.GetBytes(headers + "\r\n" + body);
                            stream.Write(response, 0, response.Length);
                        }
                    }
                } catch (Exception error) when (error is SocketException || error is IOException || error is ObjectDisposedException) {
                    if (stopped) return;
                }
            }
        }
        public void Dispose() { stopped = true; listener.Stop(); thread.Join(4000); }
    }
}
