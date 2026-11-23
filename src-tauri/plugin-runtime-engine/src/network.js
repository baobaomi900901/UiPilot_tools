// Snapshot and error semantics follow the public Windows network bridge.
(call) => {
  const stringify = JSON.stringify, parse = JSON.parse;
  const uncurryThis = (method) => Function.prototype.call.bind(method);
  const arrayIsArray = Array.isArray;
  const arrayPush = uncurryThis(Array.prototype.push);
  const ErrorConstructor = Error;
  const NumberConstructor = Number;
  const numberIsFinite = Number.isFinite;
  const objectCreate = Object.create;
  const objectDefineProperty = Object.defineProperty;
  const objectFreeze = Object.freeze;
  const objectGetOwnPropertyDescriptors = Object.getOwnPropertyDescriptors;
  const objectGetPrototypeOf = Object.getPrototypeOf;
  const objectHasOwn = Object.hasOwn;
  const objectKeys = Object.keys;
  const objectPrototype = Object.prototype;
  const objectSetPrototypeOf = Object.setPrototypeOf;
  const reflectOwnKeys = Reflect.ownKeys;
  const regexpTest = uncurryThis(RegExp.prototype.test);
  const SetConstructor = Set;
  const setHas = uncurryThis(Set.prototype.has);
  const StringConstructor = String;
  const WeakSetConstructor = WeakSet;
  const weakSetAdd = uncurryThis(WeakSet.prototype.add);
  const weakSetDelete = uncurryThis(WeakSet.prototype.delete);
  const weakSetHas = uncurryThis(WeakSet.prototype.has);
  const nullRecord = (value) => {
    objectSetPrototypeOf(value, null);
    return value;
  };
  const deepFreeze = (value, seen = new WeakSetConstructor()) => {
    if ((typeof value !== 'object' && typeof value !== 'function') || value === null || weakSetHas(seen, value)) return value;
    weakSetAdd(seen, value);
    for (const key of reflectOwnKeys(value)) deepFreeze(value[key], seen);
    return objectFreeze(value);
  };
  const fail = (code) => {
    const error = new ErrorConstructor(code);
    objectDefineProperty(error, 'name', {
      value: code,
      enumerable: true,
      configurable: true,
      writable: true,
    });
    return error;
  };
  const invalidNetworkRequest = () => fail('InvalidNetworkRequestError');
  const isRecord = (value) => {
    if (value === null || typeof value !== 'object' || arrayIsArray(value)) return false;
    const prototype = objectGetPrototypeOf(value);
    return prototype === objectPrototype || prototype === null;
  };
  const ownData = (value, allowed) => {
    if (!isRecord(value)) throw invalidNetworkRequest();
    const descriptors = objectGetOwnPropertyDescriptors(value);
    const output = objectCreate(null);
    for (const key of reflectOwnKeys(descriptors)) {
      if (typeof key !== 'string' || (allowed && !setHas(allowed, key))) throw invalidNetworkRequest();
      const descriptor = descriptors[key];
      if (!descriptor.enumerable || !objectHasOwn(descriptor, 'value')) throw invalidNetworkRequest();
      objectDefineProperty(output, key, {
        value: descriptor.value,
        enumerable: true,
        configurable: true,
        writable: true,
      });
    }
    return output;
  };
  const copyStringRecord = (value) => {
    const source = ownData(value, null);
    const output = objectCreate(null);
    for (const key of objectKeys(source)) {
      if (typeof source[key] !== 'string') throw invalidNetworkRequest();
      output[key] = source[key];
    }
    return output;
  };
  const copyJson = (value, ancestors = new WeakSetConstructor()) => {
    if (value === null || typeof value === 'string' || typeof value === 'boolean') return value;
    if (typeof value === 'number') {
      if (!numberIsFinite(value)) throw invalidNetworkRequest();
      return value;
    }
    if (typeof value !== 'object' || weakSetHas(ancestors, value)) throw invalidNetworkRequest();
    weakSetAdd(ancestors, value);
    try {
      if (arrayIsArray(value)) {
        const descriptors = objectGetOwnPropertyDescriptors(value);
        const output = [];
        for (const key of reflectOwnKeys(descriptors)) {
          if (key === 'length') continue;
          if (typeof key !== 'string' || !regexpTest(/^(0|[1-9][0-9]*)$/, key)) throw invalidNetworkRequest();
          const index = NumberConstructor(key);
          const descriptor = descriptors[key];
          if (index >= value.length || !descriptor.enumerable || !objectHasOwn(descriptor, 'value')) {
            throw invalidNetworkRequest();
          }
        }
        for (let index = 0; index < value.length; index += 1) {
          const key = StringConstructor(index);
          if (!objectHasOwn(descriptors, key)) throw invalidNetworkRequest();
          arrayPush(output, copyJson(descriptors[key].value, ancestors));
        }
        return output;
      }
      const source = ownData(value, null);
      const output = objectCreate(null);
      for (const key of objectKeys(source)) output[key] = copyJson(source[key], ancestors);
      return output;
    } finally {
      weakSetDelete(ancestors, value);
    }
  };
  const snapshotNetworkRequest = (input) => {
    const source = ownData(input, new SetConstructor(['url', 'method', 'headers', 'body', 'credential']));
    if (typeof source.url !== 'string' || (source.method !== 'GET' && source.method !== 'POST')) {
      throw invalidNetworkRequest();
    }
    const output = objectCreate(null);
    output.url = source.url;
    output.method = source.method;
    if (objectHasOwn(source, 'credential')) {
      if (typeof source.credential !== 'string' || !regexpTest(/^[a-z][a-z0-9.-]{0,63}$/, source.credential)) {
        throw invalidNetworkRequest();
      }
      output.credential = source.credential;
    }
    if (objectHasOwn(source, 'headers')) output.headers = copyStringRecord(source.headers);
    if (objectHasOwn(source, 'body')) {
      const body = ownData(source.body, new SetConstructor(['type', 'value']));
      if (!objectHasOwn(body, 'type') || !objectHasOwn(body, 'value')) throw invalidNetworkRequest();
      if (body.type === 'json') output.body = nullRecord({ type: 'json', value: copyJson(body.value) });
      else if (body.type === 'text' && typeof body.value === 'string') {
        output.body = nullRecord({ type: 'text', value: body.value });
      } else if (body.type === 'form') {
        output.body = nullRecord({ type: 'form', value: copyStringRecord(body.value) });
      } else throw invalidNetworkRequest();
    }
    return deepFreeze(output);
  };
  const networkErrorNames = deepFreeze(nullRecord({
    invalidNetworkRequest: 'InvalidNetworkRequestError',
    invalidServiceRequest: 'InvalidServiceRequestError',
    servicePermissionDenied: 'ServicePermissionDeniedError',
    serviceAlreadyUsed: 'InvalidServiceRequestError',
    credentialNotConfigured: 'CredentialNotConfiguredError',
    credentialDisabled: 'CredentialDisabledError',
    providerAuthentication: 'ProviderAuthenticationError',
    providerQuota: 'ProviderQuotaError',
    providerFailure: 'ProviderFailureError',
    providerLanguageUnsupported: 'ProviderLanguageUnsupportedError',
    permissionDenied: 'PermissionDeniedError',
    networkTargetDenied: 'NetworkTargetDeniedError',
    networkTimeout: 'NetworkTimeoutError',
    networkFailure: 'NetworkFailureError',
    credentialUnavailable: 'CredentialUnavailableError',
    networkResponseTooLarge: 'NetworkResponseTooLargeError',
    networkResponseInvalid: 'NetworkResponseInvalidError',
    networkLimitExceeded: 'NetworkLimitExceededError',
    expiredRequest: 'ExpiredRequestError',
  }));
  const mapNetworkError = (error) => {
    try {
      const source = ownData(error, new SetConstructor(['code']));
      if (reflectOwnKeys(source).length !== 1 || typeof source.code !== 'string') {
        return fail('NetworkFailureError');
      }
      const name = networkErrorNames[source.code];
      return typeof name === 'string' ? fail(name) : fail('NetworkFailureError');
    } catch (_) {
      return fail('NetworkFailureError');
    }
  };
  const network = objectFreeze(nullRecord({
    request: async function(input) {
      if (arguments.length !== 1) throw invalidNetworkRequest();
      let request;
      try { request = stringify(snapshotNetworkRequest(input)); }
      catch (_) { throw invalidNetworkRequest(); }
      const reply = parse(call('networkRequest', '', request));
      if (!reply.ok) throw mapNetworkError({ code: reply.error });
      return deepFreeze(reply.value);
    },
  }));
  const youdao = objectFreeze(nullRecord({
    translate: async function(input) {
      if (arguments.length !== 1) throw fail('InvalidServiceRequestError');
      let request;
      try {
        const fields = ownData(input, new SetConstructor(['text', 'from', 'to']));
        if (typeof fields.text !== 'string' || typeof fields.from !== 'string' || typeof fields.to !== 'string') throw invalidNetworkRequest();
        request = stringify(fields);
      } catch (_) { throw fail('InvalidServiceRequestError'); }
      const reply = parse(call('youdaoTranslate', '', request));
      if (!reply.ok) throw mapNetworkError({ code: reply.error });
      return deepFreeze(reply.value);
    },
  }));
  const baidu = objectFreeze(nullRecord({
    ocr: async function(input) {
      let request;
      try {
        if (arguments.length !== 1) throw invalidNetworkRequest();
        const fields = ownData(input, new SetConstructor(['imageId']));
        if (typeof fields.imageId !== 'string' || !fields.imageId.length || fields.imageId.length > 512) throw invalidNetworkRequest();
        request = stringify(fields);
      } catch (_) { throw fail('InvalidServiceRequestError'); }
      const reply = parse(call('baiduOcr', '', request));
      if (!reply.ok) throw mapNetworkError({ code: reply.error });
      return deepFreeze(reply.value);
    },
  }));
  return deepFreeze(nullRecord({ network, services: nullRecord({ youdao, baidu }) }));
}
