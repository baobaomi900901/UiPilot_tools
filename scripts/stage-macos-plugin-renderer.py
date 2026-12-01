#!/usr/bin/env python3
"""Stage CEF signing acceptance in a new app. Never start Chromium."""
import argparse
import ctypes
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import struct
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
COMPONENT = ROOT/'src-tauri/macos-plugin-renderer'
POLICY = json.loads((COMPONENT/'layout.json').read_bytes())
FRAMEWORK = 'Chromium Embedded Framework'
JIT = 'com.apple.security.cs.allow-jit'
BOOKMARK = 'com.apple.security.files.bookmarks.app-scope'


def require(condition, why):
    if not condition:
        raise ValueError(why)


def run(*args):
    return subprocess.run(args, check=True, stdout=subprocess.PIPE).stdout


def build_marker(exe, section=b'__uiprqa', marker=b'UIPILOT-CEF-QA06'):
    # Read the feature-specific Mach-O section. An older app ignores unknown CLI
    # arguments and would start its GUI, so do not execute it to detect features.
    with exe.open('rb') as f:
        header=f.read(32)
        require(len(header)==32,'invalid Mach-O header')
        magic,cpu,_,_,count,size,_,_=struct.unpack('<8I',header)
        require(magic==0xfeedfacf and cpu==0x0100000c and count<4096 and size<4*1024*1024,'expected thin arm64 host')
        data=f.read(size)
        for _ in range(count):
            op,length=struct.unpack_from('<II',data)
            require(8<=length<=len(data),'invalid load command')
            if op==0x19:
                sections=struct.unpack_from('<I',data,64)[0]
                require(72+80*sections<=length,'invalid Mach-O sections')
                for i in range(sections):
                    name,segment,_,cap,off=struct.unpack_from('<16s16sQQI',data,72+80*i)
                    if name.rstrip(b'\0')==section and segment.rstrip(b'\0')==b'__TEXT' and cap==16:
                        f.seek(off)
                        return f.read(16)==marker
            data=data[length:]
    return False


def manifest(bundle,name,identifier):
    contents=bundle/'Contents'
    (contents/'MacOS').mkdir(parents=True)
    (contents/'Info.plist').write_bytes(plistlib.dumps({
        'CFBundleIdentifier':identifier,'CFBundleExecutable':name,'CFBundleName':name,
        'CFBundlePackageType':'APPL','CFBundleVersion':'1','LSBackgroundOnly':True,
        'LSMinimumSystemVersion':'15.7.4'}))
    return contents/'MacOS'/name


def sign(path,identity,identifier,entitlements,work,runtime_version=None):
    args=['/usr/bin/codesign','--force','--sign',identity,'--options','runtime','--identifier',identifier]
    if runtime_version: args += ['--runtime-version',runtime_version]
    if entitlements:
        ent=work/'role.plist'
        ent.write_bytes(plistlib.dumps(entitlements))
        args+=['--entitlements',ent]
    run(*args,path)


def require_real(path):
    require(path==path.resolve(strict=True),'unexpected link in protected bundle layout')


def stage(source, destination, archive, cmake, identity, installed_documents=False):
    source=source.resolve(strict=True)
    dest=destination.parent.resolve(strict=True)/destination.name
    require(dest.suffix=='.app' and not os.path.lexists(dest) and source not in dest.parents,'expected new app outside input')
    require(identity=='-' or re.fullmatch('[0-9A-F]{40}',identity),'expected certificate SHA-1 or -')
    with tempfile.TemporaryDirectory(dir=dest.parent,prefix='.uipilot-renderer-') as temp:
        work=Path(temp);app=work/'UiPilot.app'
        run('/usr/bin/ditto',source,app)
        contents=app/'Contents'
        exe=contents/'MacOS/UiPilot_tools'
        require_real(exe)
        require_real(contents/'Info.plist')
        info=plistlib.loads((contents/'Info.plist').read_bytes())
        require(info.get('CFBundleIdentifier')=='com.uipilot.launcher' and info.get('CFBundleExecutable')==exe.name,'unexpected host')
        require(build_marker(exe),'renderer acceptance host feature missing')
        if installed_documents:
            require(build_marker(exe,b'__uiprdoc',b'UIPILOT-DOC-0001'),'signed installed acceptance host feature missing')
        run('/usr/bin/codesign','--verify','--deep','--strict',app)
        details=subprocess.run(['/usr/bin/codesign','-dvvv',app],check=True,capture_output=True,text=True).stderr
        runtime=re.search(r'^Runtime Version=([0-9]+(?:\.[0-9]+){0,2})$',details,re.MULTILINE)
        raw=run('/usr/bin/codesign','-d','--entitlements','-','--xml',app)
        rights=plistlib.loads(raw) if raw else {}
        require(rights=={} or (set(rights)=={BOOKMARK} and rights[BOOKMARK] is True),'unsupported host entitlements')
        require(not os.path.lexists(contents/'embedded.provisionprofile'),'unsupported provisioned host')
        helpers=contents/'Helpers'
        if helpers.exists(): require_real(helpers)
        else: helpers.mkdir()
        name=POLICY['name'];identifier=POLICY['id']
        component=helpers/(name+'.app')
        require(not os.path.lexists(component),'renderer already present')

        # Hash and extract the same private bytes, including if the input is later replaced.
        pinned=work/'cef.tar.bz2'
        shutil.copyfile(archive,pinned)
        with pinned.open('rb') as file:
            digest=hashlib.file_digest(file,'sha256').hexdigest()
        require(digest==POLICY['sha256'],'unexpected CEF archive')
        unpack=work/'dist';unpack.mkdir()
        run('/usr/bin/tar','-xjf',pinned,'-C',unpack)
        dist,=unpack.glob('cef_binary_*')
        cmake=cmake.resolve(strict=True)
        build=work/'wrapper'
        run(cmake,'-S',dist,'-B',build,'-G','Unix Makefiles','-DCMAKE_BUILD_TYPE=Release','-DUSE_SANDBOX=ON')
        run(cmake,'--build',build,'--target','libcef_dll_wrapper','-j','6')
        wrapper=build/'libcef_dll_wrapper/libcef_dll_wrapper.a'
        cxx=['/usr/bin/xcrun','clang++','-arch','arm64','-std=c++20','-mmacosx-version-min=15.7.4',
             '-DCEF_API_VERSION=CEF_API_VERSION_LAST','-DCEF_USE_SANDBOX','-fno-rtti','-I',dist]
        import base64
        fixture=(ROOT/'spikes/macos-media-probe/cef/concurrent.html').read_bytes()
        media_url='data:text/html;base64,'+base64.b64encode(fixture).decode('ascii')
        (work/'media-url.inc').write_text('static constexpr char kMediaUrl[]="'+media_url+'";\n')
        import sys
        sys.path.insert(0,str(ROOT/'spikes/macos-media-probe/cef'))
        from templates_material import generate
        resources=app/'Contents/Resources'
        require(resources.is_dir() and not resources.is_symlink(),'invalid app resources')
        generate(work,resources/'UiPilotTemplatesAcceptance.bin')
        cxx.extend(['-I',work,'-DUIPILOT_SIGNED_TEMPLATES','-DUIPILOT_CEF_SDK','-DUIPILOT_CEF_ASSETS'])
        if installed_documents:
            cxx.append('-DUIPILOT_SIGNED_INSTALLED')
        browser=manifest(component,name,identifier)
        if installed_documents:
            info_path=component/'Contents/Info.plist'
            role_info=plistlib.loads(info_path.read_bytes())
            role_info['UiPilotInstalledDocumentProtocol']=1
            info_path.write_bytes(plistlib.dumps(role_info))
        run(*cxx,COMPONENT/'browser.mm',wrapper,'-framework','Cocoa','-framework','Security','-o',browser)
        subprocess_bin=work/'cef-child'
        run(*cxx,ROOT/'spikes/macos-media-probe/cef/helper.cc',wrapper,'-framework','Cocoa','-o',subprocess_bin)
        frameworks=component/'Contents/Frameworks'
        fw=frameworks/(FRAMEWORK+'.framework')
        version=fw/'Versions/A'
        version.parent.mkdir(parents=True)
        run('/usr/bin/ditto',dist/'Release'/fw.name,version)
        for entry in (FRAMEWORK,'Libraries','Resources'):
            (fw/entry).symlink_to(Path('Versions/A')/entry)
        (fw/'Versions/Current').symlink_to('A')
        for lib in POLICY['libraries']:
            sign(version/'Libraries'/lib,identity,lib,{},work)
        sign(fw,identity,POLICY['frameworkId'],{},work)
        for suffix,ext,profile in POLICY['helpers']:
            role=name+' Helper'+suffix
            helper=frameworks/(role+'.app')
            role_id=identifier+'.helper'+ext
            shutil.copy2(subprocess_bin,manifest(helper,role,role_id))
            sign(helper,identity,role_id,{JIT:True} if profile=='jit' else {},work)
        sign(component,identity,identifier,{},work)
        sign(app,identity,'com.uipilot.launcher',rights,work,runtime.group(1) if runtime else None)
        run('/usr/bin/codesign','--verify','--deep','--strict',app)
        preflight_env={'HOME':str(work),'TMPDIR':str(work),'PATH':'/usr/bin:/bin'}
        report=subprocess.run([exe,'--plugin-renderer-preflight'],capture_output=True,timeout=90,env=preflight_env)
        expected=(3,'blockedSigningIdentity') if identity=='-' else (0,'eligibleNotStarted')
        require(report.returncode==expected[0] and json.loads(report.stdout)=={'status':expected[1],'rendererStarts':0},
                'staged host did not confirm the expected signing preflight')
        if os.path.lexists(contents/'XPCServices'):
            runtime=subprocess.run([exe,'--plugin-runtime-preflight'],capture_output=True,timeout=90,env=preflight_env)
            runtime_status='blockedSigningIdentity' if identity=='-' else 'eligibleNotConnected'
            require(runtime.returncode==expected[0] and json.loads(runtime.stdout)=={'status':runtime_status,'connectionsCreated':0},
                    'final host did not confirm the embedded Runtime signing profile')
            print(runtime.stdout.decode().strip())
        for mode in (('--plugin-renderer-signed-smoke','--plugin-renderer-signed-media-smoke','--plugin-renderer-signed-templates-smoke') if identity=='-' else ()):
            denied=subprocess.run([exe,mode],capture_output=True,timeout=90)
            require(denied.returncode==3 and json.loads(denied.stdout)=={'status':'blockedSigningIdentity','rendererStarts':0},
                    'ad-hoc smoke should have rejected before process creation')
        if identity=='-' and installed_documents:
            denied=subprocess.run([exe,'--plugin-renderer-signed-installed-smoke'],capture_output=True,timeout=90,env=preflight_env)
            require(denied.returncode==3 and json.loads(denied.stdout)=={'status':'blockedSigningIdentity','rendererStarts':0},
                    'installed document acceptance must reject the ad-hoc host before spawn')
        if identity=='-':
            live=subprocess.run([exe,'--plugin-renderer-signed-templates-runtime-smoke'],capture_output=True,timeout=90)
            status=json.loads(live.stdout)
            require((live.returncode,status.get('status')) in ((2,'runtimeAcceptanceBuildRequired'),(3,'blockedSigningIdentity'))
                    and status.get('rendererStarts')==0,'live Templates acceptance must reject the ad-hoc host')
        rename=ctypes.CDLL(None,use_errno=True).renamex_np
        if rename(os.fsencode(app),os.fsencode(dest),4):
            err=ctypes.get_errno()
            raise OSError(err,os.strerror(err))
        print(report.stdout.decode().strip())


if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    for arg in ['source_app','new_app','official_cef_archive','cmake']:
        parser.add_argument(arg,type=Path)
    parser.add_argument('--identity',required=True,help='certificate SHA-1 or - for a blocked ad-hoc control')
    parser.add_argument('--installed-documents',action='store_true',help='compile the Apple Team basic installed Panel/Window transport in the staged browser')
    args=parser.parse_args()
    try:
        stage(args.source_app,args.new_app,args.official_cef_archive,args.cmake,args.identity.upper(),args.installed_documents)
    except (ValueError,OSError,subprocess.SubprocessError,struct.error) as error:
        parser.exit(1,f'{error}\n')
